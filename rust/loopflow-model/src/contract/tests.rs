use serde::{de::DeserializeOwned, Serialize};
use serde_json::{json, Value};

use super::*;
use crate::session::SessionDelivery;

const FIXTURES: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../../tests/fixtures/dto");

fn fixture(name: &str) -> Value {
    let bytes = std::fs::read(format!("{FIXTURES}/contract_{name}.json")).unwrap();
    serde_json::from_slice(&bytes).unwrap()
}

#[test]
fn machine_identity_and_freshness_live_outside_the_execution_body() {
    let wire = &fixture("machine_reading")["machines"];
    let mut live = wire[0].clone();
    assert!(serde_json::from_value::<MachineReading<MachineState>>(live.clone()).is_ok());
    live["reading"]["value"]["machine"] = live["machine"].clone();
    assert!(serde_json::from_value::<MachineReading<MachineState>>(live).is_err());

    let mut unreachable = wire[2].clone();
    assert!(matches!(
        serde_json::from_value::<MachineReading<MachineState>>(unreachable.clone())
            .unwrap()
            .reading,
        MachineReadingValue::Unreachable {
            last_seen_at: Some(_),
            ..
        }
    ));
    unreachable["reading"]["value"] = wire[0]["reading"]["value"].clone();
    assert!(serde_json::from_value::<MachineReading<MachineState>>(unreachable).is_err());
}

#[test]
fn a_second_answer_gets_the_existing_winner() {
    let wire = fixture("run");
    let replies: Vec<CheckpointReplyResult> =
        serde_json::from_value(wire["answer_responses"].clone()).unwrap();
    let [CheckpointReplyResult::Accepted { answer: winner }, CheckpointReplyResult::AlreadyAnswered { answer: existing }] =
        replies.as_slice()
    else {
        panic!("fixture contains the winner and loser");
    };
    assert_eq!(existing, winner);
    assert_eq!(winner.generation, 2);
    assert_eq!(winner.answered_value, "land");
}

#[test]
fn only_the_target_steer_contract_rejects_extra_delivery_fields() {
    let mut steer = fixture("session")["steers"][0].clone();
    steer["deliveries"][0]["extra"] = json!(true);
    assert!(serde_json::from_value::<SessionDelivery>(steer["deliveries"][0].clone()).is_ok());
    let error = serde_json::from_value::<Steer>(steer).unwrap_err();
    assert!(
        error.to_string().contains("unknown field `extra`"),
        "{error}"
    );
}

fn assert_contract<T: DeserializeOwned + Serialize>(wire: &Value) -> T {
    let parsed: T = serde_json::from_value(wire.clone()).unwrap();
    assert_eq!(serde_json::to_value(&parsed).unwrap(), *wire);

    // Omit one field at a time, keeping the rest of its actual response in place
    // so this also exercises enum variants and nulls deep inside array entries.
    fn required_keys(value: &Value, pointer: &str, keys: &mut Vec<(String, String)>) {
        match value {
            Value::Object(fields) => {
                for (key, field) in fields {
                    keys.push((pointer.to_owned(), key.clone()));
                    // These members contain open JSON or revision domain names.
                    if !matches!(key.as_str(), "compiled" | "revisions" | "read_at") {
                        let escaped = key.replace('~', "~0").replace('/', "~1");
                        required_keys(field, &format!("{pointer}/{escaped}"), keys);
                    }
                }
            }
            Value::Array(entries) => {
                for (index, item) in entries.iter().enumerate() {
                    required_keys(item, &format!("{pointer}/{index}"), keys);
                }
            }
            _ => {}
        }
    }

    let mut keys = Vec::new();
    required_keys(wire, "", &mut keys);
    for (pointer, key) in keys {
        let mut missing = wire.clone();
        missing
            .pointer_mut(&pointer)
            .unwrap()
            .as_object_mut()
            .unwrap()
            .remove(&key);
        assert!(
            serde_json::from_value::<T>(missing).is_err(),
            "{} accepted missing {pointer}/{key}",
            std::any::type_name::<T>()
        );
    }
    parsed
}

#[test]
fn contract_work_round_trips_and_requires_keys() {
    let fixture = fixture("work");
    let mut work = fixture["detail"]["work"].clone();
    work["kind"] = json!("unknown");
    assert!(serde_json::from_value::<Work>(work).is_err());
    assert_contract::<WorkList>(&fixture["list"]);
    let detail = assert_contract::<WorkDetail>(&fixture["detail"]);
    assert_eq!(detail.lineage.last(), Some(&detail.work));
}

#[test]
fn contract_admission_round_trips_and_names_its_primary_run() {
    let fixture = fixture("run_admit");
    assert_contract::<RunAdmitRequest>(&fixture["request"]);
    assert_contract::<RunAdmitResult>(&fixture["result"]);
    let request: RunAdmitRequest = serde_json::from_value(fixture["request"].clone()).unwrap();
    let result: RunAdmitResult = serde_json::from_value(fixture["result"].clone()).unwrap();
    assert_eq!(
        request.machine.as_ref().unwrap().as_str(),
        "home_00000000000000000000000000000002"
    );
    assert_eq!(result.creation_id, request.creation_id);
    assert_eq!(result.workspace.work_id, Some(result.work_id));
    assert_eq!(result.workspace.primary_run_id, Some(result.run_id));

    let mut inline = fixture["request"].clone();
    inline["flow"] = json!({"kind": "inline", "yaml": "- checkpoint: review\n"});
    assert_contract::<RunAdmitRequest>(&inline);
    inline["flow"]["name"] = json!("deliver");
    assert!(serde_json::from_value::<RunAdmitRequest>(inline).is_err());
    let mut default_flow = fixture["request"].clone();
    default_flow["flow"] = Value::Null;
    assert_contract::<RunAdmitRequest>(&default_flow);
    default_flow["graph"] = json!("deliver");
    assert!(serde_json::from_value::<RunAdmitRequest>(default_flow).is_err());
}

#[test]
fn contract_work_review_round_trips_and_requires_keys() {
    assert_contract::<WorkReview>(&fixture("work_review"));
    assert_contract::<RetainedReviewPage>(&fixture("work_review_page"));
    for pr in fixture("work_review_pr").as_array().unwrap() {
        assert_contract::<LandedPr>(pr);
    }
}

#[test]
fn contract_workspace_round_trips_and_requires_keys() {
    assert_contract::<WorkspaceList>(&fixture("workspace"));
}

#[test]
fn contract_run_round_trips_and_requires_keys() {
    let fixture = fixture("run");
    assert_contract::<Vec<Run>>(&fixture["runs"]);
    assert_contract::<RunList>(&fixture["page"]);
    assert_contract::<CheckpointReplyRequest>(&fixture["answer_request"]);
    assert_contract::<Vec<CheckpointReplyResult>>(&fixture["answer_responses"]);
}

#[test]
fn contract_session_round_trips_and_requires_keys() {
    let fixture = fixture("session");
    assert_contract::<Vec<Session>>(&fixture["sessions"]);
    assert_contract::<Vec<Steer>>(&fixture["steers"]);
}

#[test]
fn contract_execution_round_trips_and_requires_keys() {
    assert_contract::<MachineState>(&fixture("machine_state"));
    assert_contract::<WorkAttendance>(&fixture("work_attendance"));
    for row in assert_contract::<Vec<WorkExecution>>(&fixture("work_executions")) {
        assert_eq!(row.status_word.as_deref(), row.status.word(row.failed));
    }
}

#[test]
fn contract_machine_readings_round_trip_and_require_keys() {
    let fleet = assert_contract::<FleetState>(&fixture("machine_reading"));
    assert_eq!(fleet.machines[3].label, None);
    let mut known = fixture("fleet_known");
    assert_contract::<FleetState>(&known);
    known["set_aside"]["state"] = json!("pending");
    assert!(serde_json::from_value::<FleetState>(known).is_err());
}

#[test]
fn machine_display_names_trim_labels_and_never_substitute_identity() {
    let mut row: MachineReading<MachineState> =
        serde_json::from_value(fixture("machine_reading")["machines"][3].clone()).unwrap();
    assert_eq!(row.display_name(), "another Machine");
    row.label = Some("  \n".into());
    assert_eq!(row.trimmed_label(), None);
    assert_eq!(row.display_name(), "another Machine");
    row.label = Some("  Workshop\n".into());
    assert_eq!(row.display_name(), "Workshop");
}

#[test]
fn contract_config_and_sync_round_trip_and_require_keys() {
    assert_contract::<ConfigExplain>(&fixture("config_explain"));
    assert_contract::<SyncStatus>(&fixture("sync"));
}

#[test]
fn repository_usage_requires_nullable_measurements_and_sync_evidence() {
    let mut wire = fixture("repository_usage");
    assert_contract::<RepositoryUsageSeries>(&wire);
    wire["unattributed"]["hours_24"]["buckets"][0]["extra"] = json!(true);
    assert!(serde_json::from_value::<RepositoryUsageSeries>(wire).is_err());
}

#[test]
fn usage_report_round_trips_and_requires_null_for_unpriced_usage() {
    let wire = fixture("usage_report");
    assert_contract::<UsageReport>(&wire);
    let report: UsageReport = serde_json::from_value(wire).unwrap();
    assert_eq!(report.skills[0].fallbacks, Some(2));
    assert_eq!(report.skills[1].fallbacks, Some(0));
    assert_eq!(report.skills[2].fallbacks, None);
    assert_eq!(report.skills[2].usage.cost_usd, None);
    assert_eq!(report.skills[2].cost_share, None);
    assert_eq!(report.top_works[0].usage.cost_usd, Some(8.0));
    assert_eq!(report.average_work_cost_usd, Some(6.0));
    assert_eq!((report.priced_work_count, report.work_count), (2, 3));
}

#[test]
fn continuity_timestamps_round_trip_as_unix_milliseconds() {
    let mut wire: Value = serde_json::from_str(include_str!(
        "../../../../tests/fixtures/dto/session_continuity.json"
    ))
    .unwrap();
    assert_contract::<SessionContinuity>(&wire);
    wire["machine_id"] = Value::Null;
    wire["draft"]["updated_at"] = json!(1796507000123_i64);
    wire["handoff"]["handed_off_at"] = json!(1796507000789_i64);
    assert_contract::<SessionContinuity>(&wire);
}

#[test]
fn checkpoint_outcomes_round_trip_all_four_states() {
    let fixture = serde_json::from_str(include_str!(
        "../../../../tests/fixtures/dto/checkpoint_outcomes.json"
    ))
    .unwrap();
    assert_contract::<Vec<CheckpointOutcome>>(&fixture);
}

#[test]
fn session_transcript_round_trips_and_requires_exact_fields() {
    let wire: Value = serde_json::from_str(include_str!(
        "../../../../tests/fixtures/dto/session_transcript.json"
    ))
    .unwrap();

    fn assert_exact<T: DeserializeOwned + Serialize>(wire: &Value) {
        assert_contract::<T>(wire);
        fn extra_fields<T: DeserializeOwned>(root: &Value, path: &str) {
            match root.pointer(path).unwrap() {
                Value::Object(fields) => {
                    let mut extra = root.clone();
                    extra.pointer_mut(path).unwrap()["unexpected"] = json!(true);
                    assert!(
                        serde_json::from_value::<T>(extra).is_err(),
                        "{} accepted an extra field at {path}",
                        std::any::type_name::<T>()
                    );
                    for key in fields.keys() {
                        extra_fields::<T>(root, &format!("{path}/{key}"));
                    }
                }
                Value::Array(items) => {
                    for i in 0..items.len() {
                        extra_fields::<T>(root, &format!("{path}/{i}"));
                    }
                }
                _ => {}
            }
        }
        extra_fields::<T>(wire, "");
    }

    assert_exact::<Vec<SessionTranscriptPage>>(&wire["pages"]);
    assert_exact::<Vec<TranscriptItemChunk>>(&wire["chunks"]);
    for key in ["agent", "model_switch"] {
        let mut page = wire["pages"][0].clone();
        page["session"].as_object_mut().unwrap().remove(key);
        assert!(
            serde_json::from_value::<SessionTranscriptPage>(page).is_err(),
            "missing {key}"
        );
    }

    let mut tool = wire["pages"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|page| page.pointer("/conversation/content/turns"))
        .flat_map(|turns| turns.as_array().into_iter().flatten())
        .flat_map(|turn| turn["items"].as_array().into_iter().flatten())
        .map(|item| &item["content"])
        .find(|content| content["kind"] == "tool")
        .expect("a pinned tool item")
        .clone();
    tool["subject"] = Value::Null;
    assert_exact::<TranscriptItemContent>(&tool);
    for key in ["subject", "working_directory", "exit_code"] {
        let mut missing = tool.clone();
        missing.as_object_mut().unwrap().remove(key);
        assert!(serde_json::from_value::<TranscriptItemContent>(missing).is_err());
    }
    let mut turn = wire["pages"]
        .as_array()
        .unwrap()
        .iter()
        .find_map(|page| page.pointer("/conversation/content/turns/0"))
        .unwrap()
        .clone();
    turn.as_object_mut().unwrap().remove("provenance");
    assert!(serde_json::from_value::<TranscriptTurn>(turn).is_err());

    for content in [
        json!({"kind": "read", "turns": [], "reason": "unexpected"}),
        json!({"kind": "facts_only", "reason": "missing", "facts": [], "turns": []}),
    ] {
        assert!(serde_json::from_value::<TranscriptContent>(content).is_err());
    }
}

#[test]
fn disk_notice_says_warning_or_unknown_and_nothing_else() {
    let wire = fixture("machine_state");
    let state: MachineState = serde_json::from_value(wire.clone()).unwrap();
    assert_eq!(state.disk.unwrap().condition, DiskCondition::Warning);

    let mut healthy = wire.clone();
    healthy["disk"] = Value::Null;
    assert!(serde_json::from_value::<MachineState>(healthy)
        .unwrap()
        .disk
        .is_none());

    let mut healthy_word = wire;
    healthy_word["disk"]["condition"] = json!("healthy");
    assert!(serde_json::from_value::<MachineState>(healthy_word).is_err());
}

#[test]
fn file_access_reports_the_responsible_subject_and_its_grant() {
    let wire = fixture("file_access");
    assert_contract::<Vec<FileAccess>>(&wire);
    for expected in serde_json::from_value::<Vec<FileAccess>>(wire).unwrap() {
        assert_eq!(
            FileAccess::new(expected.subject.clone(), expected.full_disk),
            expected
        );
    }
}
