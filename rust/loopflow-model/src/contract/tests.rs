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
fn unreachable_machine_has_no_execution_or_attention_body() {
    let wire = fixture("remote");
    let mut execution = wire["overlays"][2].clone();
    let mut attention = wire["attention"][2].clone();
    assert!(matches!(
        serde_json::from_value::<Remote<MachineState>>(execution.clone()).unwrap(),
        Remote::Unreachable {
            last_seen_at: Some(_),
            ..
        }
    ));
    assert!(matches!(
        serde_json::from_value::<Remote<ReadyList>>(attention.clone()).unwrap(),
        Remote::Unreachable {
            last_seen_at: None,
            ..
        }
    ));

    execution["value"] = wire["overlays"][0]["value"].clone();
    attention["value"] = wire["attention"][0]["value"].clone();
    for result in [
        serde_json::from_value::<Remote<MachineState>>(execution).unwrap_err(),
        serde_json::from_value::<Remote<ReadyList>>(attention).unwrap_err(),
    ] {
        assert!(
            result.to_string().contains("unknown field `value`"),
            "{result}"
        );
    }
}

#[test]
fn a_reading_nests_freshness_outside_the_machine_payload() {
    let mut overlay = fixture("machine_state");
    assert!(serde_json::from_value::<MachineState>(overlay.clone()).is_ok());
    overlay["revisions"] = json!({"planning": 10});
    assert!(serde_json::from_value::<MachineState>(overlay).is_err());

    let mut attention = fixture("ready_list");
    assert!(serde_json::from_value::<ReadyList>(attention.clone()).is_ok());
    attention["freshness"] = json!("live");
    assert!(serde_json::from_value::<ReadyList>(attention).is_err());
}

#[test]
fn attention_keys_identify_targets_across_readers() {
    let list: ReadyList = serde_json::from_value(fixture("ready_list")).unwrap();
    assert_eq!(list.items.len(), 3);
    for item in list.items {
        let expected = match item.kind {
            ReadyItemKind::Checkpoint { checkpoint } => {
                format!(
                    "checkpoint:{}:{}",
                    checkpoint.stop_id, checkpoint.generation
                )
            }
            ReadyItemKind::LandingBlocked { landing, .. } => {
                format!("landing:{}:{}", landing.id, landing.generation)
            }
            ReadyItemKind::QuotaLimit {
                account_id, limit, ..
            } => {
                format!("quota:{account_id}:{limit}")
            }
        };
        assert_eq!(item.key, expected);
    }
}

#[test]
fn a_session_handing_back_its_turn_is_not_readiness() {
    let mut ready = fixture("ready_list");
    ready["items"][0]["kind"] = json!({
        "kind": "available_session",
        "session": {
            "id": "session_00000000000000000000000000000001",
            "title": "Review",
            "state": "detached",
            "availability": "available"
        }
    });
    assert!(serde_json::from_value::<ReadyList>(ready).is_err());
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

fn assert_contract<T: DeserializeOwned + Serialize>(wire: &Value) {
    let parsed: T = serde_json::from_value(wire.clone()).unwrap();
    assert_eq!(serde_json::to_value(parsed).unwrap(), *wire);

    // Omit one field at a time, keeping the rest of its actual response in place
    // so this also exercises enum variants and nulls deep inside array entries.
    fn required_keys(value: &Value, pointer: &str, keys: &mut Vec<(String, String)>) {
        match value {
            Value::Object(fields) => {
                for (key, field) in fields {
                    keys.push((pointer.to_owned(), key.clone()));
                    // These members contain open JSON or revision domain names.
                    if !matches!(key.as_str(), "compiled" | "revisions") {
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
}

#[test]
fn contract_work_round_trips_and_requires_keys() {
    let fixture = fixture("work");
    assert_contract::<WorkList>(&fixture["list"]);
    assert_contract::<WorkDetail>(&fixture["detail"]);
    let detail: WorkDetail = serde_json::from_value(fixture["detail"].clone()).unwrap();
    assert_eq!(detail.lineage.last(), Some(&detail.work));
}

#[test]
fn contract_admission_round_trips_and_names_its_primary_run() {
    let fixture = fixture("run_admit");
    assert_contract::<RunAdmitRequest>(&fixture["request"]);
    assert_contract::<RunAdmitResult>(&fixture["result"]);
    let request: RunAdmitRequest = serde_json::from_value(fixture["request"].clone()).unwrap();
    let result: RunAdmitResult = serde_json::from_value(fixture["result"].clone()).unwrap();
    assert_eq!(result.request_id, request.request_id);
    assert_eq!(result.workspace.work_id, Some(result.work_id));
    assert_eq!(result.workspace.primary_run_id, Some(result.run_id));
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
fn contract_execution_and_attention_round_trip_and_require_keys() {
    assert_contract::<MachineState>(&fixture("machine_state"));
    assert_contract::<ReadyList>(&fixture("ready_list"));
}

#[test]
fn contract_machine_readings_round_trip_and_require_keys() {
    let fixture = fixture("remote");
    assert_contract::<Vec<Remote<MachineState>>>(&fixture["overlays"]);
    assert_contract::<Vec<Remote<ReadyList>>>(&fixture["attention"]);
}

#[test]
fn contract_config_and_sync_round_trip_and_require_keys() {
    assert_contract::<ConfigExplain>(&fixture("config_explain"));
    assert_contract::<SyncStatus>(&fixture("sync"));
}

#[test]
fn usage_report_round_trips_and_requires_null_for_unpriced_usage() {
    let wire = fixture("usage_report");
    assert_contract::<UsageReport>(&wire);
    let report: UsageReport = serde_json::from_value(wire).unwrap();
    assert_eq!(report.skills[0].fallbacks, Some(2));
    assert_eq!(report.skills[1].fallbacks, Some(0));
    assert_eq!(report.skills[2].fallbacks, None);
    assert_eq!(report.skills[2].cost_usd, None);
    assert_eq!(report.skills[2].cost_share, None);
    assert_eq!(report.top_tasks[0].cost_usd, Some(8.0));
    assert_eq!(report.average_task_cost_usd, Some(6.0));
    assert_eq!((report.priced_task_count, report.task_count), (2, 3));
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
    tool.as_object_mut().unwrap().remove("subject");
    assert!(serde_json::from_value::<TranscriptItemContent>(tool).is_err());

    for content in [
        json!({"kind": "read", "turns": [], "reason": "unexpected"}),
        json!({"kind": "facts_only", "reason": "missing", "facts": [], "turns": []}),
    ] {
        assert!(serde_json::from_value::<TranscriptContent>(content).is_err());
    }
}
