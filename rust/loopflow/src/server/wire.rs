//! Typed operations accepted by the Machine dispatcher.

use super::catalog::{self, OperationSpec};
use crate::lf::commands::{read::Read, write::Write};
pub use loopflow_execution::machine::wire::*;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

pub type ClientMessage = loopflow_execution::machine::wire::ClientMessage<Operation, Read>;

/// What a request asks for, named by its `kind`: a dotted resource and verb
/// (`task.complete`, `work.ls`).
#[derive(Debug, Serialize, Deserialize, JsonSchema)]
#[serde(untagged)]
pub enum Operation {
    Server(ServerOperation),
    Measured(MeasuredOperation),
    Read(Read),
    Write(Write),
}

impl Operation {
    pub(super) fn write(&self) -> Option<&Write> {
        match self {
            Self::Write(change) | Self::Measured(MeasuredOperation::Write { change }) => {
                Some(change)
            }
            _ => None,
        }
    }

    /// This operation's catalog row; a measurement answers with the row of
    /// the operation it wraps.
    pub(super) fn spec(&self) -> &'static OperationSpec {
        match self {
            Self::Measured(MeasuredOperation::Read { query }) => catalog::of(query),
            Self::Measured(MeasuredOperation::Write { change }) => catalog::of(change),
            operation => catalog::of(operation),
        }
    }
}

/// The ordinary operation and its per-request work receipt in one response.
#[derive(Debug, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "kind", deny_unknown_fields)]
pub enum MeasuredOperation {
    #[serde(rename = "performance.read")]
    #[schemars(extend("x-result" = generator.subschema_for::<MeasuredResult>()))]
    Read { query: Read },
    #[serde(rename = "performance.write")]
    #[schemars(extend("x-result" = generator.subschema_for::<MeasuredResult>()))]
    Write { change: Write },
}

#[derive(Debug, Serialize, Deserialize, JsonSchema)]
pub struct MeasuredResult {
    pub result: serde_json::Value,
    pub work: loopflow_storage::instrumentation::SqlReceipt,
}

#[cfg(test)]
mod tests {
    use super::ClientMessage;

    #[test]
    fn target_routing_requires_explicit_nullable_keys() {
        use serde_json::{from_str, from_value, Value};

        for fixture in [
            include_str!("../../../loopflow-execution/tests/fixtures/dto/server/session_transcript.json"),
            include_str!("../../../loopflow-execution/tests/fixtures/dto/server/session_transcript_chunk.json"),
            include_str!(
                "../../../loopflow-execution/tests/fixtures/dto/server/steer_get.json"
            ),
            include_str!("../../../loopflow-execution/tests/fixtures/dto/server/session_continuity.json"),
            include_str!("../../../loopflow-execution/tests/fixtures/dto/server/session_draft_set.json"),
            include_str!("../../../loopflow-execution/tests/fixtures/dto/server/session_draft_claim.json"),
            include_str!("../../../loopflow-execution/tests/fixtures/dto/server/session_reading_handoff.json"),
        ] {
            for key in ["work_id", "machine"] {
                let mut request: Value = from_str(fixture).unwrap();
                request["operation"].as_object_mut().unwrap().remove(key);
                assert!(from_value::<ClientMessage>(request).is_err(), "missing {key}");
            }
        }
        let send =
            include_str!("../../../loopflow-execution/tests/fixtures/dto/server/steer_send.json");
        for key in ["work_id", "machine"] {
            let mut request: Value = from_str(send).unwrap();
            request["operation"].as_object_mut().unwrap().remove(key);
            assert!(
                from_value::<ClientMessage>(request).is_err(),
                "missing {key}"
            );
        }
    }

    #[test]
    fn session_continuity_draft_save_keeps_text_out_of_debug_output() {
        let raw = include_str!(
            "../../../loopflow-execution/tests/fixtures/dto/server/session_draft_set.json"
        );
        let frame: ClientMessage = serde_json::from_str(raw).unwrap();
        let wire = serde_json::to_value(&frame).unwrap();
        let text = wire["operation"]["text"].as_str().unwrap();
        assert!(!format!("{frame:?}").contains(text));
    }

    #[test]
    fn steer_get_uses_the_same_read_for_requests_and_subscriptions() {
        use super::Operation;
        use crate::lf::commands::read::Read;
        use serde_json::{from_str, from_value, json};

        let request =
            include_str!("../../../loopflow-execution/tests/fixtures/dto/server/steer_get.json");
        let ClientMessage::Request {
            operation: Operation::Read(read @ Read::SteerGet { .. }),
            ..
        } = from_str(request).unwrap()
        else {
            panic!("steer.get requests must use Read");
        };
        let ClientMessage::Subscribe { operation, .. } = from_value(json!({
            "type": "subscribe",
            "id": "steer-get-1",
            "operation": read,
            "resume": null
        }))
        .unwrap() else {
            panic!("steer.get must accept subscribe frames");
        };
        assert_eq!(operation, read);
    }

    #[test]
    fn checkpoint_reply_requires_work_and_takes_attribution_from_the_transport() {
        let raw =
            include_str!("../../../loopflow-execution/tests/fixtures/dto/server/run_answer.json");
        let mut value: serde_json::Value = serde_json::from_str(raw).unwrap();
        let decoded: ClientMessage = serde_json::from_value(value.clone()).unwrap();
        assert_eq!(serde_json::to_value(decoded).unwrap(), value);

        let mut missing_pin = value.clone();
        missing_pin["operation"]
            .as_object_mut()
            .unwrap()
            .remove("machine");
        assert!(serde_json::from_value::<ClientMessage>(missing_pin).is_err());

        value["operation"]
            .as_object_mut()
            .unwrap()
            .remove("work_id");
        assert!(serde_json::from_value::<ClientMessage>(value.clone()).is_err());
        value["operation"]["work_id"] = serde_json::Value::Null;
        value["operation"]["answered_from"] =
            serde_json::Value::String(loopflow_model::durable::MachineId::new().to_string());
        assert!(serde_json::from_value::<ClientMessage>(value).is_err());
    }

    #[test]
    fn a_request_another_machine_sent_carries_its_secrets_and_never_prints_them() {
        let raw = include_str!(
            "../../../loopflow-execution/tests/fixtures/dto/server/machine_request.json"
        );
        let message: ClientMessage = serde_json::from_str(raw).unwrap();
        let loopflow_execution::machine::wire::ClientMessage::PeerRequest { sender, .. } = &message
        else {
            panic!("no sender: {message:?}");
        };
        assert_eq!(sender.secrets.0[0].0, "CLAUDE_CODE_OAUTH_TOKEN");
        assert!(!format!("{message:?}").contains("sk-fixture"));
        assert_eq!(
            serde_json::to_value(&message).unwrap(),
            serde_json::from_str::<serde_json::Value>(raw).unwrap()
        );
    }

    #[test]
    fn peer_reads_and_watches_carry_only_repository_scope() {
        for raw in [
            include_str!("../../../loopflow-execution/tests/fixtures/dto/server/peer_read.json"),
            include_str!(
                "../../../loopflow-execution/tests/fixtures/dto/server/peer_subscribe.json"
            ),
        ] {
            let fixture: serde_json::Value = serde_json::from_str(raw).unwrap();
            let message: ClientMessage = serde_json::from_str(raw).unwrap();
            assert_eq!(serde_json::to_value(message).unwrap(), fixture);
            for field in ["sender", "selection", "secrets", "idempotency_key"] {
                let mut extra = fixture.clone();
                extra[field] = serde_json::Value::Null;
                assert!(
                    serde_json::from_value::<ClientMessage>(extra).is_err(),
                    "{field}"
                );
            }
            for field in fixture.as_object().unwrap().keys() {
                let mut missing = fixture.clone();
                missing.as_object_mut().unwrap().remove(field);
                assert!(
                    serde_json::from_value::<ClientMessage>(missing).is_err(),
                    "{field}"
                );
            }
        }
    }

    #[test]
    fn plain_frames_never_name_a_sender_or_selection() {
        let raw = |text: &str| serde_json::from_str::<ClientMessage>(text);
        let plain = r#""id":"a","operation":{"kind":"config.catalog"}"#;
        raw(&format!(
            r#"{{"type":"request",{plain},"idempotency_key":null}}"#
        ))
        .unwrap();
        for extra in [r#""sender":null"#, r#""select":null"#] {
            assert!(raw(&format!(
                r#"{{"type":"request",{plain},"idempotency_key":null,{extra}}}"#
            ))
            .is_err());
            assert!(raw(&format!(
                r#"{{"type":"subscribe",{plain},"resume":null,{extra}}}"#
            ))
            .is_err());
        }
        // A peer frame without its sender is no frame at all.
        assert!(raw(&format!(
            r#"{{"type":"peer_request",{plain},"sender":null,"idempotency_key":null}}"#
        ))
        .is_err());
    }

    #[test]
    fn shared_client_fixtures_decode_and_round_trip_without_defaults() {
        for raw in crate::server::schema::REQUESTS.iter().copied().chain([
            include_str!(
                "../../../loopflow-execution/tests/fixtures/dto/server/attach_ticket.json"
            ),
            include_str!("../../../loopflow-execution/tests/fixtures/dto/server/cancel.json"),
            include_str!("../../../loopflow-execution/tests/fixtures/dto/server/mark.json"),
            include_str!("../../../loopflow-execution/tests/fixtures/dto/server/hello.json"),
            include_str!(
                "../../../loopflow-execution/tests/fixtures/dto/server/status_request.json"
            ),
            include_str!(
                "../../../loopflow-execution/tests/fixtures/dto/server/readiness_request.json"
            ),
            include_str!("../../../loopflow-execution/tests/fixtures/dto/server/subscribe.json"),
            include_str!("../../../loopflow-execution/tests/fixtures/dto/server/ticket.json"),
        ]) {
            let message: ClientMessage =
                serde_json::from_str(raw).unwrap_or_else(|error| panic!("{error}: {raw}"));
            assert_eq!(
                serde_json::to_value(&message).unwrap(),
                serde_json::from_str::<serde_json::Value>(raw).unwrap()
            );
        }
        // A missing field is an error, never a default.
        assert!(serde_json::from_str::<ClientMessage>(
            r#"{"type":"hello","revision":5,"min_revision":5}"#
        )
        .is_err());
        assert!(serde_json::from_str::<ClientMessage>(
            r#"{"type":"request","id":"b","operation":{"kind":"task.complete","issue":"A"}}"#
        )
        .is_err());
    }
}
