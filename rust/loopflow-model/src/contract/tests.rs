use serde_json::{json, Value};

use super::{
    AttentionItemKind, AttentionList, ExecutionOverlay, MachineReading, RunAnswerResponse,
    SteerRecord,
};
use crate::session::SessionDelivery;

const FIXTURES: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../../tests/fixtures/dto");

fn fixture(name: &str) -> Value {
    let bytes = std::fs::read(format!("{FIXTURES}/contract_{name}.json")).unwrap();
    serde_json::from_slice(&bytes).unwrap()
}

#[test]
fn unreachable_machine_has_no_execution_or_attention_body() {
    let wire = fixture("machine_reading");
    let mut execution = wire["overlays"][2].clone();
    let mut attention = wire["attention"][2].clone();
    assert!(matches!(
        serde_json::from_value::<MachineReading<ExecutionOverlay>>(execution.clone()).unwrap(),
        MachineReading::Unknown {
            last_seen_at: Some(_),
            ..
        }
    ));
    assert!(matches!(
        serde_json::from_value::<MachineReading<AttentionList>>(attention.clone()).unwrap(),
        MachineReading::Unknown {
            last_seen_at: None,
            ..
        }
    ));

    execution["value"] = wire["overlays"][0]["value"].clone();
    attention["value"] = wire["attention"][0]["value"].clone();
    for result in [
        serde_json::from_value::<MachineReading<ExecutionOverlay>>(execution).unwrap_err(),
        serde_json::from_value::<MachineReading<AttentionList>>(attention).unwrap_err(),
    ] {
        assert!(
            result.to_string().contains("unknown field `value`"),
            "{result}"
        );
    }
}

#[test]
fn a_reading_nests_freshness_outside_the_machine_payload() {
    let mut overlay = fixture("execution_overlay");
    assert!(serde_json::from_value::<ExecutionOverlay>(overlay.clone()).is_ok());
    overlay["revisions"] = json!({"planning": 10});
    assert!(serde_json::from_value::<ExecutionOverlay>(overlay).is_err());

    let mut attention = fixture("attention_read");
    assert!(serde_json::from_value::<AttentionList>(attention.clone()).is_ok());
    attention["freshness"] = json!("connected");
    assert!(serde_json::from_value::<AttentionList>(attention).is_err());
}

#[test]
fn attention_keys_identify_targets_across_readers() {
    let list: AttentionList = serde_json::from_value(fixture("attention_read")).unwrap();
    assert_eq!(list.items.len(), 4);
    for item in list.items {
        let expected = match item.kind {
            AttentionItemKind::WaitingStop { stop } => {
                format!("stop:{}:{}", stop.stop_id, stop.generation)
            }
            AttentionItemKind::AvailableSession { session } => format!("session:{}", session.id),
            AttentionItemKind::BlockedLanding { landing, .. } => {
                format!("landing:{}:{}", landing.id, landing.generation)
            }
            AttentionItemKind::QuotaExhausted {
                account_id, limit, ..
            } => {
                format!("quota:{account_id}:{limit}")
            }
        };
        assert_eq!(item.key, expected);
    }
}

#[test]
fn a_second_answer_gets_the_existing_winner() {
    let wire = fixture("run");
    let replies: Vec<RunAnswerResponse> =
        serde_json::from_value(wire["answer_responses"].clone()).unwrap();
    let [RunAnswerResponse::Accepted { answer: winner }, RunAnswerResponse::AlreadyAnswered { answer: existing }] =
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
    let error = serde_json::from_value::<SteerRecord>(steer).unwrap_err();
    assert!(
        error.to_string().contains("unknown field `extra`"),
        "{error}"
    );
}
