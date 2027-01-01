use loopflow::lf::commands::waves::{Evidence, RoadmapSnapshot};

const ROADMAP: &str = include_str!("../../../tests/fixtures/dto/roadmap_snapshot.json");

#[test]
fn abandon_outcome_requires_label_and_nullable_retained() {
    use loopflow_execution::ops::task::AbandonOutcome;
    use serde_json::{from_str, from_value, json, to_value, Value};

    let cases: Value = from_str(include_str!(
        "../../../tests/fixtures/dto/abandon_outcome.json"
    ))
    .unwrap();
    for (case, cleaned) in [("cleaned", true), ("retained", false)] {
        let wire = &cases[case];
        let outcome: AbandonOutcome = from_value(wire.clone()).unwrap();
        assert_eq!(outcome.retained.is_none(), cleaned);
        assert_eq!(to_value(outcome).unwrap(), *wire);
    }
    for invalid in [
        json!({"label": "LOO-19"}),
        json!({"retained": null}),
        json!({"label": "LOO-19", "retained": false}),
        json!({"label": "LOO-19", "cleaned": false, "retained": null}),
    ] {
        assert!(from_value::<AbandonOutcome>(invalid).is_err());
    }
}

#[test]
fn harness_catalog_requires_fields_and_keeps_the_discovery_error_nullable() {
    use loopflow::lf::commands::read::Read;
    use loopflow_model::contract::{HarnessCatalog, HarnessDetail};
    use serde_json::{from_str, from_value, to_value, Value};

    let catalog: Value = from_str(include_str!(
        "../../../tests/fixtures/dto/harness_models.json"
    ))
    .unwrap();
    let answer: Value = from_str(include_str!(
        "../../loopflow-execution/tests/fixtures/dto/server/harness_catalog_answer.json"
    ))
    .unwrap();
    assert_eq!(answer["result"], catalog);
    assert_eq!(
        to_value(from_value::<HarnessCatalog>(catalog.clone()).unwrap()).unwrap(),
        catalog
    );
    for field in ["model_switch", "models_error"] {
        let mut missing = catalog["harnesses"][0].clone();
        missing.as_object_mut().unwrap().remove(field);
        assert!(from_value::<HarnessDetail>(missing).is_err(), "{field}");
    }
    let request: Value = from_str(include_str!(
        "../../loopflow-execution/tests/fixtures/dto/server/harness_catalog.json"
    ))
    .unwrap();
    let mut read = request["operation"].clone();
    assert!(from_value::<Read>(read.clone()).is_ok());
    read.as_object_mut().unwrap().remove("refresh");
    assert!(from_value::<Read>(read).is_err());
}

#[test]
fn session_switch_requires_outcome_and_keeps_nullable_fields() {
    use loopflow_model::contract::SessionSwitchResult;
    use serde_json::{from_str, from_value, to_value, Value};

    let answer: Value = from_str(include_str!(
        "../../loopflow-execution/tests/fixtures/dto/server/session_restart_answer.json"
    ))
    .unwrap();
    let wire = &answer["result"];
    assert_eq!(
        to_value(from_value::<SessionSwitchResult>(wire.clone()).unwrap()).unwrap(),
        *wire
    );
    let mut missing = wire.clone();
    missing.as_object_mut().unwrap().remove("outcome");
    assert!(from_value::<SessionSwitchResult>(missing).is_err());
    let mut default_model = wire.clone();
    default_model["agent"]["model"] = Value::Null;
    assert!(from_value::<SessionSwitchResult>(default_model.clone()).is_ok());
    default_model["agent"]
        .as_object_mut()
        .unwrap()
        .remove("model");
    assert!(from_value::<SessionSwitchResult>(default_model).is_err());
    for field in ["agent", "receipt"] {
        let mut nullable = wire.clone();
        nullable[field] = Value::Null;
        assert!(from_value::<SessionSwitchResult>(nullable.clone()).is_ok());
        nullable.as_object_mut().unwrap().remove(field);
        assert!(from_value::<SessionSwitchResult>(nullable).is_err());
    }
}

#[test]
fn session_image_save_uses_nullable_selectors_and_redacts_bytes() {
    use loopflow::server::wire::ClientMessage;
    use loopflow_model::contract::SessionImageSaved;
    use serde_json::{from_str, from_value, to_value, Value};

    let request: Value = from_str(include_str!(
        "../../loopflow-execution/tests/fixtures/dto/server/session_image_save.json"
    ))
    .unwrap();
    let decoded = from_value::<ClientMessage>(request.clone()).unwrap();
    let payload = request["operation"]["content_base64"].as_str().unwrap();
    assert!(!format!("{decoded:?}").contains(payload));
    assert_eq!(to_value(decoded).unwrap(), request);
    for field in ["machine", "work_id"] {
        let mut incomplete = request.clone();
        incomplete["operation"]
            .as_object_mut()
            .unwrap()
            .remove(field);
        assert!(from_value::<ClientMessage>(incomplete).is_err());
    }
    let answer: Value = from_str(include_str!(
        "../../loopflow-execution/tests/fixtures/dto/server/session_image_save_answer.json"
    ))
    .unwrap();
    let wire: Value = from_str(include_str!(
        "../../../tests/fixtures/dto/session_image_saved.json"
    ))
    .unwrap();
    assert_eq!(answer["result"], wire);
    assert_eq!(
        to_value(from_value::<SessionImageSaved>(wire.clone()).unwrap()).unwrap(),
        wire
    );
}

#[test]
fn session_live_tail_requires_nullable_lines() {
    use loopflow_model::contract::SessionLiveTail;
    use serde_json::{from_str, from_value, to_value, Value};

    let wire: Value = from_str(include_str!(
        "../../../tests/fixtures/dto/session_live_tail.json"
    ))
    .unwrap();
    let response: Value = from_str(include_str!(
        "../../loopflow-execution/tests/fixtures/dto/server/session_live_tail_answer.json"
    ))
    .unwrap();
    assert_eq!(response["result"], wire["active"]);
    for name in ["active", "waiting", "inactive"] {
        let value = &wire[name];
        let tail = from_value::<SessionLiveTail>(value.clone()).unwrap();
        assert_eq!(to_value(tail).unwrap(), *value);
        for field in ["session_id", "lines", "transcript_anchor"] {
            let mut missing = value.clone();
            missing.as_object_mut().unwrap().remove(field);
            assert!(from_value::<SessionLiveTail>(missing).is_err());
        }
        let mut unknown = value.clone();
        unknown["revision"] = 1.into();
        assert!(from_value::<SessionLiveTail>(unknown).is_err());
    }
}

#[test]
fn session_draft_writes_require_a_nullable_id() {
    use loopflow::server::wire::ServerOperation;
    use serde_json::{from_str, from_value, to_value, Value};

    for fixture in [
        include_str!("../../loopflow-execution/tests/fixtures/dto/server/session_draft_set.json"),
        include_str!(
            "../../loopflow-execution/tests/fixtures/dto/server/session_reading_handoff.json"
        ),
    ] {
        let mut operation = from_str::<Value>(fixture).unwrap()["operation"].take();
        let parsed = from_value::<ServerOperation>(operation.clone()).unwrap();
        assert_eq!(to_value(parsed).unwrap(), operation);
        operation["draft_id"] = Value::Null;
        assert!(from_value::<ServerOperation>(operation.clone()).is_ok());
        operation.as_object_mut().unwrap().remove("draft_id");
        assert!(from_value::<ServerOperation>(operation).is_err());
    }
}

#[test]
fn session_continuity_keeps_nullable_metadata_and_private_claim_text_distinct() {
    use loopflow_model::contract::{SessionContinuity, SessionDraftClaim};
    use serde_json::{from_str, from_value, to_value, Value};

    let wire: Value = from_str(include_str!(
        "../../../tests/fixtures/dto/session_continuity.json"
    ))
    .unwrap();
    let response: Value = from_str(include_str!(
        "../../loopflow-execution/tests/fixtures/dto/server/session_continuity_answer.json"
    ))
    .unwrap();
    assert_eq!(response["result"], wire);
    assert_eq!(
        to_value(from_value::<SessionContinuity>(wire.clone()).unwrap()).unwrap(),
        wire
    );
    let mut missing_id = wire.clone();
    missing_id["draft"].as_object_mut().unwrap().remove("id");
    assert!(from_value::<SessionContinuity>(missing_id).is_err());
    for field in ["machine_id", "draft", "handoff", "claimed_draft_id"] {
        let mut missing = wire.clone();
        missing[field] = Value::Null;
        assert!(from_value::<SessionContinuity>(missing.clone()).is_ok());
        missing.as_object_mut().unwrap().remove(field);
        assert!(from_value::<SessionContinuity>(missing).is_err());
    }
    let answer: Value = from_str(include_str!(
        "../../loopflow-execution/tests/fixtures/dto/server/session_draft_claim_answer.json"
    ))
    .unwrap();
    let claim: SessionDraftClaim = from_value(answer["result"].clone()).unwrap();
    assert_eq!(
        claim.continuity.claimed_draft_id.as_ref(),
        Some(&claim.continuity.draft.as_ref().unwrap().id)
    );
    assert!(!format!("{claim:?}").contains(&claim.text.0));
    assert_eq!(to_value(claim).unwrap(), answer["result"]);
    let mut leaked = wire;
    leaked["text"] = answer["result"]["text"].clone();
    assert!(from_value::<SessionContinuity>(leaked).is_err());
}

#[test]
fn steer_receipt_requires_its_delivery_and_nullable_machine() {
    use loopflow_execution::engine::steer::SteerReceipt;
    let task = include_str!("../../../tests/fixtures/dto/task_steer_receipt.json");
    let session: serde_json::Value = serde_json::from_str(include_str!(
        "../../loopflow-execution/tests/fixtures/dto/server/steer_sent.json"
    ))
    .unwrap();
    for wire in [
        serde_json::from_str(task).unwrap(),
        session["result"].clone(),
    ] {
        assert_eq!(
            serde_json::to_value(serde_json::from_value::<SteerReceipt>(wire.clone()).unwrap())
                .unwrap(),
            wire
        );
        for field in ["runs_on", "sessions"] {
            let mut missing = wire.clone();
            missing["delivery"].as_object_mut().unwrap().remove(field);
            assert!(serde_json::from_value::<SteerReceipt>(missing).is_err());
        }
        let mut missing = wire;
        missing.as_object_mut().unwrap().remove("identifier");
        assert!(serde_json::from_value::<SteerReceipt>(missing).is_err());
    }
}

#[test]
fn roadmap_requires_lifecycle_and_working_group() {
    use loopflow::lf::commands::waves::RoadmapTask;
    let wire: serde_json::Value = serde_json::from_str(include_str!(
        "../../../tests/fixtures/dto/task_concepts.json"
    ))
    .unwrap();
    let row = &wire[0]["tasks"][0];
    for field in ["lifecycle", "working_group"] {
        let mut missing = row.clone();
        missing.as_object_mut().unwrap().remove(field);
        assert!(serde_json::from_value::<RoadmapTask>(missing).is_err());
    }
    let task: RoadmapTask = serde_json::from_value(row.clone()).unwrap();
    assert_eq!(serde_json::to_value(task).unwrap(), *row);
}

#[test]
fn roadmap_rejects_selectors_in_work_ids() {
    use loopflow::lf::commands::waves::RoadmapTask;

    let wire: serde_json::Value = serde_json::from_str(ROADMAP).unwrap();
    let row = &wire["tasks"]["items"][0];
    for path in ["/task/id", "/task/parent_id", "/runtime/work_id"] {
        let mut invalid = row.clone();
        *invalid.pointer_mut(path).unwrap() = "LOO-1".into();
        assert!(
            serde_json::from_value::<RoadmapTask>(invalid).is_err(),
            "{path}"
        );
    }
}

#[test]
fn task_comments_keep_authorship_and_require_every_field() {
    use loopflow_execution::work::task::comment::TaskCommentAuthor;
    use loopflow_execution::work::task::comment::TaskComments;
    let json = include_str!("../../../tests/fixtures/dto/task_comments.json");
    let thread: TaskComments = serde_json::from_str(json).unwrap();
    assert_eq!(thread.comments[0].author, TaskCommentAuthor::Integration);
    assert_eq!(
        thread.comments[2].author,
        TaskCommentAuthor::Person { name: None }
    );
    assert_eq!(
        thread.comments[3].author,
        TaskCommentAuthor::Session {
            session_id: "session_05214bdabd2e4f66b4a8951aac87e9e7".into(),
            requester: Some("Maya".into())
        }
    );
    // What `lf task steer ISSUE MESSAGE --json` prints is exactly what Swift decodes,
    // including explicit nulls Swift requires to be present.
    assert_eq!(
        serde_json::to_value(&thread).unwrap(),
        serde_json::from_str::<serde_json::Value>(json).unwrap()
    );
    let mut missing: serde_json::Value = serde_json::from_str(json).unwrap();
    missing["comments"][0]
        .as_object_mut()
        .unwrap()
        .remove("author");
    assert!(serde_json::from_value::<TaskComments>(missing).is_err());
}

#[test]
fn roadmap_round_trips_and_keeps_workspace_facts() {
    let roadmap: RoadmapSnapshot = serde_json::from_str(ROADMAP).unwrap();
    // Each Task is written once, under the roadmap; Waves do not repeat them.
    assert_eq!(
        serde_json::to_value(&roadmap).unwrap(),
        serde_json::from_str::<serde_json::Value>(ROADMAP).unwrap()
    );
    let Evidence::Ok { items, .. } = roadmap.wave_tasks(&roadmap.waves[0]) else {
        panic!("fixture has Project evidence")
    };
    assert_eq!(items[0].task.id, items[0].runtime.as_ref().unwrap().work_id);
    assert_eq!(
        items[0]
            .reference
            .workspace
            .as_ref()
            .unwrap()
            .machine_label
            .as_deref(),
        Some("build-server")
    );
    assert!(
        serde_json::to_value(&roadmap.waves[0].project).unwrap()["value"]
            .get("graph")
            .is_none()
    );
    assert_eq!(
        items[0].reference.workspace.as_ref().unwrap().local_exists,
        Some(false)
    );
    let pr = items[1].reference.pull_request.as_ref().unwrap();
    assert_eq!(pr.number, 899);
    assert_eq!(pr.phase, loopflow_model::plan::PublishedPrPhase::Open);
}

#[test]
fn session_history_lists_turns_beside_observations() {
    let input = include_str!("../../../tests/fixtures/dto/session_history.json");
    let history: serde_json::Value = serde_json::from_str(input).unwrap();
    let turns: Vec<loopflow_execution::session::Turn> =
        serde_json::from_value(history["turns"].clone()).unwrap();
    let events: Vec<loopflow_execution::session::SessionEvent> =
        serde_json::from_value(history["events"].clone()).unwrap();
    assert_eq!(turns[0].thread.as_str(), "thread_fixture");
    assert_eq!(turns[0].status.as_deref(), Some("completed"));
    assert!(turns[0].lf_process_id.is_none());
    assert_eq!(
        turns[0].usage.as_ref().unwrap().usage.total_input_tokens,
        Some(20)
    );
    assert_eq!(
        events[0].kind,
        loopflow_execution::session::SessionEventKind::Observed
    );
    assert!(events[0].provider_turn.is_none());
    assert_eq!(
        serde_json::to_value(&turns).unwrap(),
        history["turns"],
        "a turn round-trips"
    );
}

fn assert_all_keys_required<T: serde::Serialize + serde::de::DeserializeOwned>(value: &T) {
    let wire = serde_json::to_value(value).unwrap();
    for key in wire.as_object().unwrap().keys() {
        let mut missing = wire.clone();
        missing.as_object_mut().unwrap().remove(key);
        assert!(serde_json::from_value::<T>(missing).is_err(), "{key}");
    }
}

#[test]
fn tracker_connect_requires_the_key_even_for_asana() {
    use loopflow_execution::ops::tracker::TrackerConnectResult;
    let fixture: serde_json::Value = serde_json::from_str(include_str!(
        "../../../tests/fixtures/dto/tracker_connect.json"
    ))
    .unwrap();
    for provider in ["linear", "asana"] {
        let wire = &fixture[provider];
        let result: TrackerConnectResult = serde_json::from_value(wire.clone()).unwrap();
        assert_eq!(serde_json::to_value(&result).unwrap(), *wire);
        assert_all_keys_required(&result);
    }
}

#[test]
fn task_files_share_exact_bases_rename_paths_and_lossless_revisions() {
    use loopflow_execution::ops::workspace::files;

    #[derive(serde::Serialize, serde::Deserialize)]
    struct Files {
        symbols: files::WorkspaceSymbols,
        grep: files::WorkspaceGrepResults,
        find: files::WorkspaceFileInventory,
        directory: files::WorkspaceDirectory,
        changes: files::WorkspaceChangesSnapshot,
        diff: files::WorkspaceDiffSnapshot,
        file: files::WorkspaceFileSnapshot,
        image: files::WorkspaceFileSnapshot,
        save: files::WorkspaceFileSave,
        watch: files::WorkspaceFilesRevision,
    }
    let json = include_str!("../../../tests/fixtures/dto/task_files.json");
    let files: Files = serde_json::from_str(json).unwrap();
    assert_all_keys_required(&files.changes);
    assert_eq!(files.changes.base_commit, files.diff.base_commit);
    assert_all_keys_required(&files.file);
    assert_all_keys_required(&files.image);
    assert_all_keys_required(&files.save);
    assert_all_keys_required(files.save.recovery.as_ref().unwrap());
    assert_all_keys_required(&files.watch);
    assert_all_keys_required(&files.find);
    assert_all_keys_required(&files.diff);
    assert_all_keys_required(&files.changes.files[0]);
    assert_eq!(files.changes.commits[0].parent, files.changes.base_commit);
    assert_eq!(files.changes.files[0].old_path.as_deref(), Some("old.txt"));
    assert_eq!(files.changes.files[0].changes, 1);
    assert_eq!(files.file.content.as_deref(), Some("\u{feff}notes\r\n"));
    assert_eq!(files.image.data.as_deref(), Some("iVBORw0KGgo="));
    assert_eq!(files.watch.scratch_files.len(), 1);
    assert_eq!(files.watch.scratch_files[0].path, ".lf/scratch/notes.md");
    assert_eq!(
        serde_json::to_value(files).unwrap(),
        serde_json::from_str::<serde_json::Value>(json).unwrap()
    );
}

#[test]
fn session_workspace_requires_nullable_workspace_and_work_ids() {
    use loopflow_execution::ops::session::SessionWorkspace;
    use serde_json::{from_value, to_value, Value};

    let session: Value =
        serde_json::from_str(include_str!("../../../tests/fixtures/dto/session.json")).unwrap();
    let mut workspace = session["workspace"].clone();
    workspace["task_id"] = Value::Null;
    let unbound: SessionWorkspace = from_value(workspace.clone()).unwrap();
    assert_eq!(unbound.task_id, None);
    assert_eq!(to_value(unbound).unwrap(), workspace);
    assert!(workspace["id"].is_string());
    workspace["id"] = Value::Null;
    let display: SessionWorkspace = from_value(workspace.clone()).unwrap();
    assert_eq!(display.id, None);
    assert_eq!(to_value(display).unwrap(), workspace);
    for key in ["id", "task_id"] {
        let mut missing = workspace.clone();
        missing.as_object_mut().unwrap().remove(key);
        assert!(from_value::<SessionWorkspace>(missing).is_err());
    }
}

#[test]
fn session_input_history_retains_distinct_native_results_and_unknown_process() {
    let value: loopflow::lf::commands::session_history::SessionHistory = serde_json::from_str(
        include_str!("../../../tests/fixtures/dto/session_history_summary.json"),
    )
    .unwrap();
    assert_eq!(value.origin.as_ref().unwrap().name(), "mini");
    assert_eq!(value.providers.len(), 2);
    assert_eq!(value.providers[0].outcome.as_deref(), Some("failed"));
    assert!(value.providers[0].lf_process_id.is_none());
    assert_eq!(value.providers[0].usage.input_tokens, None);
    assert_eq!(value.providers[1].usage.input_tokens, Some(0));
    assert_eq!(value.status(), "failed → completed");
    let encoded = serde_json::to_value(&value).unwrap();
    let mut missing = encoded.clone();
    missing.as_object_mut().unwrap().remove("origin");
    assert!(
        serde_json::from_value::<loopflow::lf::commands::session_history::SessionHistory>(missing)
            .is_err()
    );
    assert!(encoded.get("subjects").is_none());
    assert!(encoded.get("outcome").is_none());
    assert_eq!(
        serde_json::from_value::<loopflow::lf::commands::session_history::SessionHistory>(encoded)
            .unwrap(),
        value
    );
}

#[test]
fn work_list_area_section_round_trips() {
    use loopflow_storage::execution::TaskSection;
    let fixture = include_str!("../../../tests/fixtures/dto/work_list_area_section.json");
    let section: TaskSection = serde_json::from_str(fixture).unwrap();
    assert_eq!(section, TaskSection::Area);
    assert_eq!(serde_json::to_string(&section).unwrap(), fixture.trim());
}

#[test]
fn task_detail_says_each_fact_once() {
    use loopflow::lf::commands::task_row::TaskDetail;
    let json = include_str!("../../../tests/fixtures/dto/task_detail.json");
    let detail: TaskDetail = serde_json::from_str(json).unwrap();
    assert_eq!(detail.plan.spend_usd, Some(1.25));
    assert_eq!(
        detail.task.parent_id.as_ref(),
        detail.parent.as_ref().map(|row| &row.work.id)
    );
    assert!(detail.parent.as_ref().unwrap().work.parent_id.is_none());
    assert_eq!(
        detail.evidence.lifecycle,
        Some(loopflow_execution::durable::TaskState::Active)
    );
    assert_eq!(
        detail.evidence.position.as_ref().unwrap().step.as_deref(),
        Some("after-demo")
    );
    let graph = detail.graph.as_ref().unwrap();
    assert_eq!(graph.current_step, Some(4));
    assert_eq!(graph.control.label, "after-demo");
    assert_eq!(
        graph.control.action,
        loopflow_execution::task_graph::WorkflowAction::Continue
    );
    assert_eq!(graph.sentence, "At breakpoint after-demo.");
    let conversation = detail
        .sessions
        .iter()
        .find(|session| Some(&session.id) == detail.conversation.as_ref())
        .unwrap();
    assert_eq!(
        conversation.status_line.as_deref(),
        Some("died 12:01 (exit 137) · starts again 12:02"),
        "the server's sentence, printed as given"
    );
    assert_eq!(
        detail.auto.as_ref().unwrap().by.to_string(),
        "wave config",
        "a Wave's `auto: on` turned it on"
    );
    assert_eq!(
        serde_json::to_value(&detail).unwrap(),
        serde_json::from_str::<serde_json::Value>(json).unwrap()
    );
}

#[test]
fn task_detail_requires_where_it_runs_and_whose_reading_it_is() {
    use loopflow::lf::commands::task_row::{TaskDetail, TaskReading};
    let wire: serde_json::Value =
        serde_json::from_str(include_str!("../../../tests/fixtures/dto/task_detail.json")).unwrap();
    let mut missing = wire.clone();
    missing.as_object_mut().unwrap().remove("reading");
    assert!(serde_json::from_value::<TaskDetail>(missing).is_err());
    let mut missing = wire.clone();
    missing.as_object_mut().unwrap().remove("runs_on");
    assert!(serde_json::from_value::<TaskDetail>(missing).is_err());
    let mut missing = wire.clone();
    missing.as_object_mut().unwrap().remove("lifecycle");
    assert!(serde_json::from_value::<TaskDetail>(missing).is_err());
    let mut missing = wire.clone();
    missing["task"]
        .as_object_mut()
        .unwrap()
        .remove("short_name");
    assert!(serde_json::from_value::<TaskDetail>(missing).is_err());

    let mut elsewhere = wire;
    elsewhere["lifecycle"] = serde_json::Value::Null;
    elsewhere["runs_on"] = serde_json::json!({
        "machine": {"id": "home_0b0b0b0b0b0b0b0b0b0b0b0b0b0b0b0b", "label": "modal-3"},
        "since": 1_763_900_000
    });
    elsewhere["reading"] =
        serde_json::json!({"kind": "unobserved", "reason": "modal-3 is not registered here"});
    let detail: TaskDetail = serde_json::from_value(elsewhere.clone()).unwrap();
    assert!(detail.evidence.lifecycle.is_none());
    assert_eq!(
        detail.reading,
        TaskReading::Unobserved {
            reason: "modal-3 is not registered here".into()
        }
    );
    assert_eq!(
        detail.evidence.runs_on.as_ref().unwrap().machine.name(),
        "modal-3"
    );
    assert_eq!(serde_json::to_value(&detail).unwrap(), elsewhere);
}

#[test]
fn task_status_preserves_canonical_work_and_tracker_state() {
    use loopflow::lf::commands::waves::DesktopTaskPane;
    let json = include_str!("../../../tests/fixtures/dto/task_status.json");
    let wire: serde_json::Value = serde_json::from_str(json).unwrap();
    for (record, field) in [("tracker_state", "synced_at"), ("task", "parent_id")] {
        let mut missing = wire.clone();
        missing[record].as_object_mut().unwrap().remove(field);
        assert!(
            serde_json::from_value::<DesktopTaskPane>(missing).is_err(),
            "{record}.{field}"
        );
    }
    let pane: DesktopTaskPane = serde_json::from_value(wire).unwrap();
    assert_eq!(pane.plan.spend_usd, None);
    let parent = pane.parent.as_ref().unwrap();
    let task = pane.task.as_ref().unwrap();
    assert_eq!(parent.work.identifier, "LOO-1");
    assert_eq!(task.parent_id.as_ref(), Some(&parent.work.id));
    assert_eq!(pane.children[0].work.parent_id.as_ref(), Some(&task.id));
    assert_eq!(pane.children[0].work.identifier, "LOO-3");
    assert_eq!(task.title, "Route incoming mail");
    let link = &pane.plan.links[0];
    assert_eq!(link.kind, "project");
    assert_eq!(link.external_id, "project-gmail");
    assert_ne!(link.work_id, task.id);
    assert_eq!(pane.tracker_state.synced_at, Some(1790683200));
    assert_eq!(
        pane.tracker_state.state,
        loopflow_execution::store::PlanningState::Available
    );
    assert!(!pane.plan_stale);
    assert!(pane.plan_error.is_none());
    assert!(pane.execution.is_none());
    assert_eq!(pane.overview.as_ref().unwrap().sessions.len(), 1);
    assert_eq!(pane.comments.as_ref().unwrap().comments.len(), 1);
    let ownership = pane.ownership.as_ref().unwrap();
    assert_eq!(
        ownership.owner.as_ref().unwrap().to_string(),
        "Jack Heart on mini"
    );
    assert_eq!(
        ownership
            .log
            .iter()
            .map(|entry| entry.kind)
            .collect::<Vec<_>>(),
        [
            loopflow_execution::durable::OwnershipKind::Claim,
            loopflow_execution::durable::OwnershipKind::Claim
        ]
    );
    let value: serde_json::Value = serde_json::from_str(json).unwrap();
    assert_eq!(serde_json::to_value(&pane).unwrap(), value);
    for field in ["plan_stale", "graph_processes", "parent", "children"] {
        let mut missing = value.clone();
        missing.as_object_mut().unwrap().remove(field);
        assert!(
            serde_json::from_value::<DesktopTaskPane>(missing).is_err(),
            "{field}"
        );
    }
}

#[test]
fn a_died_run_carries_where_it_died_and_how_to_restart() {
    use loopflow_execution::ops::task_execution::TaskExecutionSnapshot;
    let json = include_str!("../../../tests/fixtures/dto/task_execution_died.json");
    let execution: TaskExecutionSnapshot = serde_json::from_str(json).unwrap();
    let value: serde_json::Value = serde_json::from_str(json).unwrap();
    assert_eq!(serde_json::to_value(&execution).unwrap(), value);
    assert_eq!(execution.died.as_ref().unwrap().at_step, "implement");
    assert!(execution.reason.contains("`lf run LOO-12`"));
    let mut missing = value;
    missing.as_object_mut().unwrap().remove("died");
    assert!(serde_json::from_value::<TaskExecutionSnapshot>(missing).is_err());
}

#[test]
fn graph_compositions_round_trip_distinct_compositions_and_required_children() {
    use loopflow_execution::graph::compiled::GraphCatalogEntry;
    let json = include_str!("../../../tests/fixtures/dto/graph_composition.json");
    let entry: GraphCatalogEntry = serde_json::from_str(json).unwrap();
    let value: serde_json::Value = serde_json::from_str(json).unwrap();
    assert_eq!(serde_json::to_value(&entry).unwrap(), value);
    let mut missing = value.clone();
    missing["workflow"]
        .as_object_mut()
        .unwrap()
        .remove("delivery");
    assert!(serde_json::from_value::<GraphCatalogEntry>(missing).is_err());
    let mut missing = value;
    missing["composition"]["items"][2]
        .as_object_mut()
        .unwrap()
        .remove("items");
    assert!(serde_json::from_value::<GraphCatalogEntry>(missing).is_err());
    let catalog: Vec<GraphCatalogEntry> = serde_json::from_str(include_str!(
        "../../../tests/fixtures/dto/graph_catalog.json"
    ))
    .unwrap();
    assert!(catalog[0].composition.is_some() && catalog[1].composition.is_none());
    for field in ["included_by", "runs", "workflow"] {
        let mut missing = serde_json::to_value(&catalog[0]).unwrap();
        missing.as_object_mut().unwrap().remove(field);
        assert!(
            serde_json::from_value::<GraphCatalogEntry>(missing).is_err(),
            "{field}"
        );
    }
}

#[test]
fn prepared_checkout_retains_owning_home_without_starting_execution() {
    let json = include_str!("../../../tests/fixtures/dto/task_checkout.json");
    let snapshot: loopflow_execution::ops::task::TaskSnapshot = serde_json::from_str(json).unwrap();
    assert_eq!(
        snapshot.machine_id.as_ref().unwrap().as_str(),
        "home_00000000000000000000000000000001"
    );
    assert_eq!(
        snapshot.worktree.as_deref(),
        Some("/src/loopflow.workspace")
    );
    assert!(snapshot.provider.is_none());
    assert!(snapshot.pr.is_none());
    let parent = snapshot.stack_parent.as_ref().unwrap();
    assert_eq!(parent.identifier, "LOO-290");
    assert_eq!(parent.pr_number, None);
    assert!(!snapshot.branch.as_ref().unwrap().is_empty());
    assert_eq!(
        snapshot.execution.state,
        loopflow_execution::ops::task_execution::TaskExecutionState::Idle
    );
    assert_eq!(
        snapshot.started_by.as_ref().unwrap().to_string(),
        "Session \"LOO-291 task\" for Maya"
    );
    let auto = snapshot.auto.as_ref().unwrap();
    assert_eq!(auto.state, loopflow_storage::sqlite::AutoState::Off);
    assert_eq!(auto.by.to_string(), "Maya");
    assert_eq!(
        serde_json::to_value(&snapshot).unwrap(),
        serde_json::from_str::<serde_json::Value>(json).unwrap()
    );
    let mut missing = serde_json::to_value(&snapshot).unwrap();
    missing.as_object_mut().unwrap().remove("completion");
    assert!(
        serde_json::from_value::<loopflow_execution::ops::task::TaskSnapshot>(missing).is_err()
    );
}

#[test]
fn a_parked_task_names_the_arrival_its_conversation_can_continue() {
    let wire: serde_json::Value = serde_json::from_str(include_str!(
        "../../../tests/fixtures/dto/task_graph_breakpoint.json"
    ))
    .unwrap();
    let graph: loopflow_execution::task_graph::TaskGraph =
        serde_json::from_value(wire.clone()).unwrap();
    assert_eq!(graph.step(), "after-research");
    assert_eq!(graph.breakpoints, ["after-research"]);
    assert_eq!(graph.waiting_step(), Some("after-research"));
    assert_eq!(serde_json::to_value(graph).unwrap(), wire);
}

#[test]
fn task_work_preserves_sessions_graph_runs_and_graph() {
    let input = include_str!("../../../tests/fixtures/dto/task_work.json");
    let work: loopflow_execution::task_work::TaskWork = serde_json::from_str(input).unwrap();
    assert_eq!(work.sessions.len(), 2);
    assert_eq!(work.graph_processes.len(), 1);
    let graph = work.graph.as_ref().expect("fixture Task has a graph");
    assert_eq!(
        graph.position,
        loopflow_execution::task_graph::TaskGraphPosition::Run {
            step: "review-design".into(),
            at: "implement".into(),
            lf_process_id: work.graph_processes[0].summary.id.to_string(),
            running: true,
        }
    );
    assert_eq!(graph.step(), "review-design");
    assert_eq!(graph.breakpoints, ["review-design", "demo"]);
    assert!(graph.waiting_step().is_none());
    let line: Vec<_> = graph
        .steps
        .iter()
        .map(|step| (step.name.as_str(), step.kind))
        .collect();
    use loopflow_execution::task_graph::WorkflowStepKind;
    assert_eq!(
        line,
        [
            ("plan", WorkflowStepKind::Stage),
            ("review-design", WorkflowStepKind::StageWithBreakpoint),
            ("build", WorkflowStepKind::Stage),
            ("demo", WorkflowStepKind::Breakpoint)
        ]
    );
    assert_eq!(graph.current_step, Some(2));
    assert_eq!(graph.control.label, "build · implement");
    assert_eq!(
        graph.control.action,
        loopflow_execution::task_graph::WorkflowAction::Pause
    );
    assert_eq!(
        graph.sentence,
        "build is running implement. You are next needed at demo."
    );
    assert_eq!(
        serde_json::to_value(work).unwrap(),
        serde_json::from_str::<serde_json::Value>(input).unwrap()
    );
}

#[test]
fn a_breakpoint_position_requires_the_nullable_blocker() {
    use loopflow_execution::task_graph::{TaskGraph, TaskGraphPosition};

    let mut wire: serde_json::Value = serde_json::from_str(include_str!(
        "../../../tests/fixtures/dto/task_graph_breakpoint.json"
    ))
    .unwrap();
    let graph: TaskGraph = serde_json::from_value(wire.clone()).unwrap();
    assert!(matches!(
        graph.position,
        TaskGraphPosition::Breakpoint { blocker: None, .. }
    ));
    assert_eq!(serde_json::to_value(graph).unwrap(), wire);
    wire["position"].as_object_mut().unwrap().remove("blocker");
    assert!(serde_json::from_value::<TaskGraph>(wire).is_err());
}

#[test]
fn context_report_keeps_unknown_sources_distinct_from_zero() {
    use loopflow_execution::context_usage::{ContextReport, ContextSource};
    let input = include_str!("../../../tests/fixtures/dto/context_report.json");
    let report: ContextReport = serde_json::from_str(input).unwrap();
    assert_eq!(
        serde_json::to_value(&report).unwrap(),
        serde_json::from_str::<serde_json::Value>(input).unwrap()
    );
    let steers = &report.steps[0].sources[4];
    assert_eq!(steers.source, ContextSource::Steers);
    assert_eq!((steers.count, steers.over_budget), (Some(384), false));
    assert!(report.steps[1]
        .sources
        .iter()
        .all(|usage| usage.tokens.is_none()));
    assert_eq!(ContextReport::new(report.steps.clone()), report);
}

#[test]
fn graph_detail_keeps_its_launched_graph_and_every_step() {
    let input = include_str!("../../../tests/fixtures/dto/graph_detail.json");
    let detail: loopflow_execution::durable::GraphProcessDetail =
        serde_json::from_str(input).unwrap();
    assert_eq!(detail.steps.len(), 6);
    // The running step is the second pass of the node the loop returned to.
    let running = detail.steps.last().unwrap();
    assert_eq!((running.key, running.completed_at), (0, None));
    assert_eq!(detail.current, Some(running.key));
    assert_eq!(
        serde_json::to_value(detail).unwrap(),
        serde_json::from_str::<serde_json::Value>(input).unwrap()
    );
}

#[test]
fn subscribe_frames_carry_each_reads_json_result() {
    use loopflow_execution::read_stream::SubscriptionFrame;
    let entries: Vec<serde_json::Value> = serde_json::from_str(include_str!(
        "../../../tests/fixtures/dto/subscribe_frames.json"
    ))
    .unwrap();
    let envelope = |frame: &serde_json::Value| {
        let mut keys: Vec<_> = frame.as_object().unwrap().keys().cloned().collect();
        keys.sort();
        keys
    };
    let written = serde_json::to_value(SubscriptionFrame::<()> {
        answers: None,
        unavailable: Some("gone".into()),
        body: None,
        work: None,
        read_at: None,
    })
    .unwrap();
    for entry in &entries {
        let frame = &entry["frame"];
        assert_eq!(envelope(frame), envelope(&written), "{}", entry["read"]);
        let body = frame["body"].clone();
        assert_eq!(body.is_null(), frame["unavailable"].is_string());
        if body.is_null() {
            continue;
        }
        fn read<T: serde::de::DeserializeOwned + serde::Serialize>(body: &serde_json::Value) {
            let typed: T = serde_json::from_value(body.clone()).unwrap();
            assert_eq!(&serde_json::to_value(typed).unwrap(), body);
        }
        match entry["part"].as_str().unwrap() {
            "planning" => read::<RoadmapSnapshot>(&body),
            // Desktop's Session rows are pinned by `sessions.json`; the subscription carries them as listed.
            "sessions" => assert!(body
                .as_array()
                .unwrap()
                .iter()
                .all(|row| row["id"].is_string())),
            "task" => read::<loopflow::lf::commands::waves::DesktopTaskPane>(&body),
            "work_activity" => {
                read::<loopflow::lf::commands::activity::WorkActivitySnapshot>(&body)
            }
            "plan_home" => {
                assert_eq!(body["tracker"], serde_json::Value::Null);
                assert!(body.get("plan").is_none());
                assert_eq!(body["hub"]["machine"], "mini");
                assert_eq!(
                    body["hub"]["machine_id"],
                    "home_11111111111111111111111111111111"
                );
                assert_eq!(
                    body["hub"]["line"],
                    "Hub mini, failing since Nov 18 06:02, 1 unsent, 3 not taken."
                );
                assert_eq!(body["hub"]["unsent"], 1);
                assert_eq!(body["hub"]["not_taken"]["count"], 3);
                assert_eq!(
                    body["hub"]["not_taken"]["reason"],
                    "Task task_11111111111111111111111111111111 could not be written: invalid data: Work belongs to another repository"
                );
            }
            other => panic!("unknown subscription {other}"),
        }
    }
}

#[test]
fn work_completed_requires_pending_even_when_done() {
    use loopflow::lf::commands::waves::TaskCompleted;
    use serde_json::{from_str, from_value, to_value, Value};

    let receipts: Value = from_str(include_str!(
        "../../../tests/fixtures/dto/work_completed.json"
    ))
    .unwrap();
    for key in ["waiting", "done"] {
        let mut wire = receipts[key].clone();
        let receipt: TaskCompleted = from_value(wire.clone()).unwrap();
        assert_eq!(receipt.pending.is_some(), key == "waiting");
        assert_eq!(to_value(receipt).unwrap(), wire);
        wire.as_object_mut().unwrap().remove("pending");
        assert!(from_value::<TaskCompleted>(wire).is_err());
    }
}

#[test]
fn task_delivery_preserves_execution_and_due_unstarted_tasks() {
    use loopflow::lf::commands::waves::RoadmapTask;
    use loopflow_model::delivery::QueuedCompletion;
    let json = include_str!("../../../tests/fixtures/dto/task_delivery_rows.json");
    let rows: std::collections::BTreeMap<String, RoadmapTask> = serde_json::from_str(json).unwrap();
    let pending = &rows["pending"];
    let completion = pending
        .runtime
        .as_ref()
        .unwrap()
        .completion
        .as_ref()
        .unwrap();
    assert_eq!(
        completion,
        &QueuedCompletion::of("W2-SOURCE", None, Some("follow-through needs resolution"))
    );
    assert_eq!(pending.condition.reason, completion.sentence);
    assert_eq!(pending.actions.reason, completion.sentence);
    assert_eq!(pending.next_move.reason, completion.sentence);
    let mut missing = serde_json::to_value(&rows["completed_running"]).unwrap();
    missing["runtime"]
        .as_object_mut()
        .unwrap()
        .remove("completion");
    assert!(serde_json::from_value::<RoadmapTask>(missing).is_err());
    assert_eq!(
        rows["completed_running"].runtime.as_ref().unwrap().status,
        loopflow_execution::durable::TaskState::Done
    );
    assert_eq!(
        rows["completed_running"].execution,
        rows["pending"].execution
    );
    assert!(rows["due"].runtime.is_none());
    assert_eq!(rows["due"].task.due_date.as_deref(), Some("2026-10-08"));
    assert_eq!(
        serde_json::to_value(&rows).unwrap(),
        serde_json::from_str::<serde_json::Value>(json).unwrap()
    );
    let mut missing = serde_json::to_value(&rows["pending"]).unwrap();
    missing.as_object_mut().unwrap().remove("run_control");
    assert!(serde_json::from_value::<RoadmapTask>(missing).is_err());
}

#[test]
fn composed_lifecycle_hides_the_run_but_retains_carrier_history() {
    use loopflow::lf::commands::waves::{DesktopTaskPane, RoadmapTask};
    let captures: serde_json::Value = serde_json::from_str(include_str!(
        "../../../tests/fixtures/dto/task_lifecycle.json"
    ))
    .unwrap();
    for phase in ["merged", "completed", "arrived"] {
        let capture = &captures[phase];
        let status: DesktopTaskPane = serde_json::from_value(capture["status"].clone()).unwrap();
        let row: RoadmapTask = serde_json::from_value(capture["row"].clone()).unwrap();
        let overview = status.overview.unwrap();
        assert_eq!(overview.graph_processes.len(), status.graph_processes.len());
        let execution = status.execution.unwrap();
        assert_eq!(overview.graph, execution.work.graph);
        assert_eq!(row.runtime.as_ref().unwrap().status, execution.status);
        if phase != "merged" {
            assert_eq!(
                execution.status,
                loopflow_execution::durable::TaskState::Done
            );
            assert!(execution.work.graph.is_none());
        }
    }
    assert_eq!(
        captures["merged"]["status"]["execution"]["work"]["graph"]["position"]["running"],
        true
    );
    let carrier = |phase: &str| &captures[phase]["status"]["graph_processes"][0]["entry"];
    assert_eq!(carrier("completed")["id"], carrier("merged")["id"]);
    assert_eq!(carrier("arrived")["id"], carrier("merged")["id"]);
    assert_eq!(carrier("completed")["state"], "current");
    assert_eq!(carrier("arrived")["state"], "completed");
}

#[test]
fn tracker_sync_preserves_sent_actions_and_retirement_notices() {
    use loopflow_execution::store::planning_sync::{ActionOwnerKind, TrackerKind};
    use loopflow_execution::store::sqlite::tracker_actions::ActionPhase;
    let value: serde_json::Value = serde_json::from_str(include_str!(
        "../../../tests/fixtures/dto/tracker_sync.json"
    ))
    .unwrap();
    let sync: loopflow_execution::store::planning_sync::TrackerSync =
        serde_json::from_value(value.clone()).unwrap();
    assert_eq!(sync.actions[1].phase, ActionPhase::Sent);
    assert_eq!(sync.actions[2].change, "title");
    assert_eq!(sync.actions[2].local_value, "Local title");
    assert_eq!(sync.actions[2].phase, ActionPhase::Retired);
    assert_eq!(serde_json::to_value(&sync).unwrap(), value);
    assert_eq!(
        sync.lines()[2],
        "title · retired · the tracker kept a different value"
    );
    assert_eq!(sync.actions[1].owner_kind, ActionOwnerKind::Project);
    assert_eq!(sync.actions[0].tracker, TrackerKind::Linear);
    let mut unknown = value;
    // Released Git lines are gone with Git planning.
    unknown["actions"][0]["tracker"] = serde_json::json!("git");
    assert!(
        serde_json::from_value::<loopflow_execution::store::planning_sync::TrackerSync>(unknown)
            .is_err()
    );
}

#[test]
fn context_explanation_reports_the_tracker_sync_time() {
    use loopflow_execution::ops::context::ContextExplanation;

    let json = include_str!("../../../tests/fixtures/dto/context_explanation.json");
    let mut wire: serde_json::Value = serde_json::from_str(json).unwrap();
    let report: ContextExplanation = serde_json::from_value(wire.clone()).unwrap();
    assert_eq!(report.tracker_synced_at, Some(1_791_499_900));
    assert!(report
        .render()
        .lines()
        .any(|line| line == "Tracker synced: 1791499900"));
    assert_eq!(serde_json::to_value(report).unwrap(), wire);

    wire["tracker_synced_at"] = serde_json::Value::Null;
    let report: ContextExplanation = serde_json::from_value(wire.clone()).unwrap();
    assert!(report
        .render()
        .lines()
        .any(|line| line == "Tracker synced: unknown"));
    wire.as_object_mut().unwrap().remove("tracker_synced_at");
    assert!(serde_json::from_value::<ContextExplanation>(wire).is_err());
}

#[test]
fn task_run_explanations_preserve_actions_and_missing_evidence() {
    use loopflow_execution::ops::task::{TaskRunAction, TaskRunExplanation};
    let json = include_str!("../../../tests/fixtures/dto/task_run_explanations.json");
    let reports: Vec<TaskRunExplanation> = serde_json::from_str(json).unwrap();
    assert!(matches!(
        &reports[0].action,
        Some(TaskRunAction::Run { take_up: true, stops_at: Some(step), .. }) if step == "after-explore"
    ));
    assert!(matches!(
        &reports[1].action,
        Some(TaskRunAction::Run { take_up: false, from, stops_at: Some(step), .. }) if from == "demo" && step == "after-demo"
    ));
    assert!(matches!(
        &reports[2].action,
        Some(TaskRunAction::End { take_up: false, .. })
    ));
    assert!(reports[3].action.is_none());
    assert_eq!(
        serde_json::to_value(reports).unwrap(),
        serde_json::from_str::<serde_json::Value>(json).unwrap()
    );
    let mut missing: serde_json::Value = serde_json::from_str(json).unwrap();
    missing[0].as_object_mut().unwrap().remove("unavailable");
    assert!(serde_json::from_value::<Vec<TaskRunExplanation>>(missing).is_err());
}

#[test]
fn work_links_carry_readable_labels_routes_and_conversation_relation() {
    use loopflow::lf::commands::open::{ConversationRelation, WorkLink};
    let json = include_str!("../../../tests/fixtures/dto/work_links.json");
    let links: Vec<WorkLink> = serde_json::from_str(json).unwrap();
    assert_eq!(
        links[0].conversation,
        ConversationRelation::OtherConversation
    );
    assert!(links[0].target.execution_machine.is_some());
    assert_all_keys_required(&links[0].target);
    assert_all_keys_required(&links[0].route);
    assert!(links[0].route.host.is_none());
    assert_eq!(links[1].conversation, ConversationRelation::Unknown);
    assert!(links[1].url.contains("?repository="));
    assert_eq!(links[1].target.path.as_deref(), Some("src/example.rs"));
    assert_eq!(links[1].target.line, Some(42));
    assert_eq!(
        serde_json::to_value(links).unwrap(),
        serde_json::from_str::<serde_json::Value>(json).unwrap()
    );
    let mut missing: serde_json::Value = serde_json::from_str(json).unwrap();
    missing[0].as_object_mut().unwrap().remove("fallback_argv");
    assert!(serde_json::from_value::<Vec<WorkLink>>(missing).is_err());
}

#[test]
fn session_resume_explanations_preserve_intent_and_unavailable_evidence() {
    use loopflow::lf::commands::context::{SessionResumeExplanation, SessionResumeIntent};
    let wire: serde_json::Value = serde_json::from_str(include_str!(
        "../../../tests/fixtures/dto/session_resume_explanations.json"
    ))
    .unwrap();
    let reports: Vec<SessionResumeExplanation> = serde_json::from_value(wire.clone()).unwrap();
    assert_eq!(
        reports[0].action.as_ref().unwrap().intent,
        SessionResumeIntent::Start
    );
    assert!(!reports[0].action.as_ref().unwrap().fork);
    assert_eq!(
        reports[1].action.as_ref().unwrap().intent,
        SessionResumeIntent::Resume
    );
    assert!(!reports[1].action.as_ref().unwrap().fork);
    assert!(reports[1].action.as_ref().unwrap().prepare_only);
    assert_eq!(
        reports[2].action.as_ref().unwrap().intent,
        SessionResumeIntent::View
    );
    assert!(!reports[2].action.as_ref().unwrap().fork);
    assert!(!reports[2].unavailable.is_empty());
    let new_thread = reports[4].action.as_ref().unwrap();
    assert_eq!(new_thread.intent, SessionResumeIntent::NewThread);
    assert_eq!(new_thread.agent.as_deref(), Some("codex"));
    assert!(reports[3].action.is_none());
    assert!(reports[3].state.is_none());
    assert!(reports[3].opening.is_none());
    assert_eq!(serde_json::to_value(&reports).unwrap(), wire);
    for field in ["resolution", "opening", "impediments", "unavailable"] {
        let mut missing = wire[0].clone();
        missing.as_object_mut().unwrap().remove(field);
        assert!(serde_json::from_value::<SessionResumeExplanation>(missing).is_err());
    }
}

#[test]
fn work_authors_preserve_names_and_historical_attribution() {
    let fixture = include_str!("../../../tests/fixtures/dto/work_authors.json");
    let authors: Vec<loopflow_execution::durable::Author> = serde_json::from_str(fixture).unwrap();
    assert_eq!(
        authors[1],
        loopflow_execution::durable::Author::Named("Fixture author".into())
    );
    assert_eq!(
        serde_json::to_value(authors).unwrap(),
        serde_json::from_str::<serde_json::Value>(fixture).unwrap()
    );
}

#[test]
fn session_steers_say_when_each_was_read() {
    let fixture = include_str!("../../../tests/fixtures/dto/session_steers.json");
    let page: loopflow_execution::steer::SessionSteerPage = serde_json::from_str(fixture).unwrap();
    assert_eq!(page.items[0].delivered_at, Some(1794000000));
    assert_eq!((page.items[1].delivered_at, page.pending), (None, 1));
    assert_eq!(
        page.waiting.as_deref(),
        Some("will read it when you submit your draft")
    );
    assert_eq!(
        serde_json::to_value(page).unwrap(),
        serde_json::from_str::<serde_json::Value>(fixture).unwrap()
    );
    // A page missing a nullable key is not a complete page.
    let partial = fixture.replace(r#""delivered_at": null"#, r#""unrelated": null"#);
    assert!(serde_json::from_str::<loopflow_execution::steer::SessionSteerPage>(&partial).is_err());
    let mut page: serde_json::Value = serde_json::from_str(fixture).unwrap();
    page["waiting"] = serde_json::Value::Null;
    assert!(
        serde_json::from_value::<loopflow_execution::steer::SessionSteerPage>(page.clone())
            .unwrap()
            .waiting
            .is_none()
    );
    page.as_object_mut().unwrap().remove("waiting");
    assert!(serde_json::from_value::<loopflow_execution::steer::SessionSteerPage>(page).is_err());
}

#[test]
fn unplaced_wave_preserves_nullable_machine() {
    let fixture: serde_json::Value = serde_json::from_str(include_str!(
        "../../../tests/fixtures/dto/unplaced_wave.json"
    ))
    .unwrap();
    let wave: loopflow::lf::commands::waves::WaveSnapshot =
        serde_json::from_value(fixture.clone()).unwrap();
    assert!(wave.machine.is_none());
    assert_eq!(wave.active_tasks, 1);
    assert_eq!(serde_json::to_value(wave).unwrap(), fixture);
}

#[test]
fn repository_identity_preserves_explicit_local_locators() {
    use loopflow_execution::durable::RepositoryIdentity;
    let json = include_str!("../../../tests/fixtures/dto/repository_identity.json");
    let identity: RepositoryIdentity = serde_json::from_str(json).unwrap();
    assert_eq!(identity.locators.len(), 2);
    assert_eq!(identity.id, identity.locators[1]);
    assert_eq!(
        serde_json::to_value(&identity).unwrap(),
        serde_json::from_str::<serde_json::Value>(json).unwrap()
    );
    let mut missing = serde_json::to_value(&identity).unwrap();
    missing.as_object_mut().unwrap().remove("locators");
    assert!(serde_json::from_value::<RepositoryIdentity>(missing).is_err());
}

#[test]
fn task_planning_explanations_preserve_intent_and_effects() {
    use loopflow_execution::ops::task::{TaskPlanningAction, TaskPlanningExplanation};
    let json = include_str!("../../../tests/fixtures/dto/task_planning_explanations.json");
    let reports: Vec<TaskPlanningExplanation> = serde_json::from_str(json).unwrap();
    assert!(matches!(
        &reports[0].action,
        Some(TaskPlanningAction::Create {
            project: Some(_),
            ..
        })
    ));
    assert!(
        matches!(&reports[1].action, Some(TaskPlanningAction::Edit { revision: 3, fields }) if fields == &["title", "assignee"])
    );
    assert!(matches!(
        &reports[2].action,
        Some(TaskPlanningAction::Comment {
            message: Some(_),
            steer: true,
            refresh: false
        })
    ));
    assert!(matches!(
        &reports[3].action,
        Some(TaskPlanningAction::Comment {
            message: None,
            refresh: true,
            ..
        })
    ));
    assert!(
        matches!(&reports[5].action, Some(TaskPlanningAction::Move { wave, project, previous_project })
        if wave.as_deref() == Some("destination-wave") && project.as_deref() == Some("destination-project") && previous_project.as_deref() == Some("source-project"))
    );
    assert!(reports[4].action.is_none());
    assert!(!reports[4].impediments.is_empty());
    assert_eq!(
        serde_json::to_value(reports).unwrap(),
        serde_json::from_str::<serde_json::Value>(json).unwrap()
    );
    let mut missing: serde_json::Value = serde_json::from_str(json).unwrap();
    missing[0].as_object_mut().unwrap().remove("effects");
    assert!(serde_json::from_value::<Vec<TaskPlanningExplanation>>(missing).is_err());
}

#[test]
fn task_checkout_explanations_keep_proposals_separate_from_admission() {
    use loopflow_execution::ops::task::{TaskCheckoutBehavior, TaskCheckoutExplanation};
    let json = include_str!("../../../tests/fixtures/dto/task_checkout_explanations.json");
    let reports: Vec<TaskCheckoutExplanation> = serde_json::from_str(json).unwrap();
    for (report, behavior) in reports.iter().zip([
        TaskCheckoutBehavior::Prepare,
        TaskCheckoutBehavior::Reuse,
        TaskCheckoutBehavior::Restore,
    ]) {
        assert_eq!(report.action.as_ref().unwrap().behavior, behavior);
        assert!(!report.unavailable.is_empty());
    }
    assert!(reports[3].action.is_none());
    assert_eq!(
        serde_json::to_value(reports).unwrap(),
        serde_json::from_str::<serde_json::Value>(json).unwrap()
    );
}

#[test]
fn task_locations_preserve_owner_freshness_and_unavailable_evidence() {
    use loopflow_execution::durable::{TaskLocation, TaskLocationObservation};
    let wire: serde_json::Value = serde_json::from_str(include_str!(
        "../../../tests/fixtures/dto/task_locations.json"
    ))
    .unwrap();
    let readings: Vec<TaskLocationObservation> = serde_json::from_value(wire.clone()).unwrap();
    assert!(matches!(
        readings[0].location,
        TaskLocation::Recorded {
            checkout: Some(_),
            ..
        }
    ));
    assert!(matches!(
        readings[1].location,
        TaskLocation::Recorded { checkout: None, .. }
    ));
    assert!(matches!(readings[2].location, TaskLocation::Unrecorded));
    assert!(matches!(
        readings[3].location,
        TaskLocation::Unavailable { .. }
    ));
    assert_eq!(serde_json::to_value(readings).unwrap(), wire);
}

#[test]
fn task_overview_excludes_diagnostic_process_history() {
    let input = include_str!("../../../tests/fixtures/dto/task_overview.json");
    let overview: loopflow_execution::task_work::TaskOverview =
        serde_json::from_str(input).unwrap();
    assert_eq!(
        overview.graph.as_ref().unwrap().control.action,
        loopflow_execution::task_graph::WorkflowAction::Wait
    );
    assert_eq!(
        serde_json::to_value(loopflow_execution::task_graph::WorkflowControl {
            action: loopflow_execution::task_graph::WorkflowAction::Pausing,
            label: "Pausing: deliver · land".into(),
        })
        .unwrap(),
        serde_json::json!({"action": "pausing", "label": "Pausing: deliver · land"})
    );
    assert_eq!(
        serde_json::to_value(overview).unwrap(),
        serde_json::from_str::<serde_json::Value>(input).unwrap()
    );
}

#[test]
fn closed_task_pages_round_trip_plan_rows_and_their_continuation() {
    use loopflow::lf::commands::waves::ClosedTaskPageSnapshot;
    let fixture = include_str!("../../../tests/fixtures/dto/closed_task_page.json");
    let page: ClosedTaskPageSnapshot = serde_json::from_str(fixture).unwrap();
    assert_eq!(page.tasks[0].task.ended_at, Some(1784053800));
    assert_eq!(page.next.as_deref(), Some(page.tasks[0].task.id.as_str()));
    assert_eq!(
        serde_json::to_value(&page).unwrap(),
        serde_json::from_str::<serde_json::Value>(fixture).unwrap()
    );
}

#[test]
fn retention_summary_keeps_states_expiries_and_policies_exactly() {
    use loopflow_execution::transcript::summary::{AgeBucket, RetentionSummary};
    use loopflow_execution::transcript::RetentionState;
    use loopflow_harness::transcript::ExpiryPolicy;
    let json = include_str!("../../../tests/fixtures/dto/retention_summary.json");
    let summary: RetentionSummary = serde_json::from_str(json).unwrap();
    assert_eq!(summary.groups[1].age, AgeBucket::UnderQuarter);
    assert_eq!(summary.groups[1].state, RetentionState::Facts);
    assert_eq!(summary.homes[1].policy, ExpiryPolicy::Kept);
    assert_eq!(summary.harnesses[1].next_expiry, None);
    // What `lf machine doctor --retention --json` prints is exactly what Swift decodes.
    assert_eq!(
        serde_json::to_value(&summary).unwrap(),
        serde_json::from_str::<serde_json::Value>(json).unwrap()
    );
    let mut missing: serde_json::Value = serde_json::from_str(json).unwrap();
    missing["harnesses"][0]
        .as_object_mut()
        .unwrap()
        .remove("unknown");
    assert!(serde_json::from_value::<RetentionSummary>(missing).is_err());
}

#[test]
fn wave_added_receipt_round_trips() {
    use loopflow_execution::ops::wave_lifecycle::WaveAdded;
    let json = include_str!("../../../tests/fixtures/dto/wave_added.json");
    let added: WaveAdded = serde_json::from_str(json).unwrap();
    assert!(added.created);
    assert_eq!(
        serde_json::to_value(&added).unwrap(),
        serde_json::from_str::<serde_json::Value>(json).unwrap()
    );
}

#[test]
fn task_create_answers_with_the_conversation_without_a_planning_row() {
    use loopflow::lf::commands::task_create::TaskCreated;
    let json = include_str!("../../../tests/fixtures/dto/task_create_receipt.json");
    let answers: Vec<TaskCreated> = serde_json::from_str(json).unwrap();
    let admitted = &answers[0];
    assert_eq!(admitted.milestone, "admitted");
    assert_eq!(admitted.graph.as_deref(), Some("code"));
    let session = admitted.session.as_ref().unwrap();
    assert_eq!(Some(&session.id), admitted.session_id.as_ref());
    assert!(!session.open_argv.is_empty());
    // A headless `-b` run has no conversation.
    assert_eq!(answers[1].session_id, None);
    assert!(answers[1].session.is_none());
    assert_eq!(
        admitted.launch_error.as_deref(),
        Some("Server has 64 connections; retry shortly")
    );
    assert_eq!(answers[1].launch_error, None);
    assert_all_keys_required(&answers[1]);
    assert_all_keys_required(&answers[1].task);
    assert_eq!(
        serde_json::to_value(&answers).unwrap(),
        serde_json::from_str::<serde_json::Value>(json).unwrap()
    );
}

#[test]
fn work_creation_receipt_carries_one_work_row() {
    use loopflow::lf::commands::task_create::WorkCreated;
    let json = include_str!("../../../tests/fixtures/dto/work_create_receipt.json");
    let created: WorkCreated = serde_json::from_str(json).unwrap();
    assert_eq!(created.receipt.task.short_name.as_deref(), Some("sync"));
    assert_eq!(
        created.receipt.task.parent_id.as_ref(),
        created.receipt.parent.as_ref().map(|row| &row.id)
    );
    assert_eq!(
        serde_json::to_value(&created).unwrap(),
        serde_json::from_str::<serde_json::Value>(json).unwrap()
    );
}

#[test]
fn creation_recovery_dispositions_round_trip() {
    use loopflow_execution::store::sqlite::creation::CreationReceipt;
    let json = include_str!("../../../tests/fixtures/dto/creation_lookup.json");
    let receipts: Vec<CreationReceipt> = serde_json::from_str(json).unwrap();
    assert_eq!(receipts[0].kind, "work.create");
    assert_eq!(
        receipts[0].task_id.as_ref().unwrap().as_str(),
        receipts[0].result.as_ref().unwrap()["task"]["id"]
    );
    assert_all_keys_required(&receipts[0]);
    assert_eq!(
        serde_json::to_value(receipts).unwrap(),
        serde_json::from_str::<serde_json::Value>(json).unwrap()
    );
}

#[test]
fn opening_receipts_distinguish_focus_from_attachment() {
    use loopflow::lf::commands::open::{OpenReceipt, OpenStatus};
    let json = include_str!("../../../tests/fixtures/dto/open_receipts.json");
    let receipts: Vec<OpenReceipt> = serde_json::from_str(json).unwrap();
    assert_eq!(
        receipts
            .iter()
            .map(|receipt| receipt.status)
            .collect::<Vec<_>>(),
        [
            OpenStatus::Opening,
            OpenStatus::Usable,
            OpenStatus::Focused,
            OpenStatus::Failed
        ]
    );
    assert_eq!(
        serde_json::to_value(receipts).unwrap(),
        serde_json::from_str::<serde_json::Value>(json).unwrap()
    );
}
