//! The JSON Schema of the protocol, generated from the wire types. `lf server
//! describe` prints it; the fixtures in `rust/loopflow-execution/tests/fixtures/dto/server/` validate
//! against it.

use schemars::generate::SchemaSettings;
use schemars::{json_schema, JsonSchema, Schema, SchemaGenerator};
use serde_json::{json, Value};

use super::catalog;
use super::wire::{ClientMessage, Hello, ServerMessage, Welcome, MIN_REVISION, REVISION};

/// One document. Its root accepts any message either side sends; each
/// operation names what it answers in `x-result`. The serialize contract keeps
/// nullable fields required, as both sides send them.
pub fn describe() -> Value {
    let mut generator = SchemaSettings::draft2020_12()
        .for_serialize()
        .into_generator();
    let client = generator.subschema_for::<ClientMessage>();
    let server = generator.subschema_for::<ServerMessage>();
    generator.subschema_for::<Hello>();
    generator.subschema_for::<Welcome>();
    let close = generator.subschema_for::<loopflow_execution::transport::wire::Close>();
    let mut schema = json!({
        "$schema": "https://json-schema.org/draft/2020-12/schema",
        "title": "Loopflow server protocol",
        "x-revision": REVISION,
        "x-min-revision": MIN_REVISION,
        "oneOf": [client, server],
        "x-terminal-close": {"tag": 7, "payload": close},
        "$defs": generator.take_definitions(true),
    });
    add_examples(&mut schema);
    add_catalog(&mut schema);
    schema
}

const OPERATIONS: [&str; 4] = ["Read", "Write", "ServerOperation", "MeasuredOperation"];

/// Say on each operation what its catalog row says.
fn add_catalog(schema: &mut Value) {
    for group in OPERATIONS {
        for arm in schema["$defs"][group]["oneOf"]
            .as_array_mut()
            .expect("an operation enum is a oneOf of its kinds")
        {
            let kind = arm["properties"]["kind"]["const"]
                .as_str()
                .expect("an operation arm names its kind");
            let spec = catalog::spec(kind).expect("every operation has a catalog row");
            arm["x-effect"] = json!(spec.effect);
            arm["x-subscribable"] = json!(spec.subscribable);
            arm["x-callers"] = json!(spec.callers);
            arm["x-audience"] = json!(spec.audience);
            arm["x-replay"] = json!(spec.replay);
            arm["x-runs"] = json!(spec.runs);
        }
    }
}

/// Put each recorded exchange beside its operation: the request's operation
/// in `examples`, what it answered in `x-result-example`.
fn add_examples(schema: &mut Value) {
    let parse =
        |text: &str| -> Value { serde_json::from_str(text).expect("embedded fixtures are JSON") };
    let mut requests: std::collections::BTreeMap<String, Vec<Value>> = Default::default();
    for text in REQUESTS {
        let operation = parse(text)["operation"].clone();
        let kind = operation["kind"]
            .as_str()
            .expect("an operation names its kind");
        requests.entry(kind.to_owned()).or_default().push(operation);
    }
    let mut results: std::collections::BTreeMap<&str, Value> = Default::default();
    for (_, kind, text) in RESPONSES {
        results
            .entry(kind)
            .or_insert_with(|| parse(text)["result"].clone());
    }
    for group in OPERATIONS {
        let Some(arms) = schema["$defs"][group]["oneOf"].as_array_mut() else {
            continue;
        };
        for arm in arms {
            let Some(kind) = arm["properties"]["kind"]["const"]
                .as_str()
                .map(str::to_owned)
            else {
                continue;
            };
            if let Some(examples) = requests.remove(&kind) {
                arm["examples"] = Value::Array(examples);
            }
            if let Some(result) = results.get(kind.as_str()) {
                arm["x-result-example"] = result.clone();
            }
        }
    }
}

/// Recorded requests, embedded so `describe` needs no source tree. Each
/// names its operation; a test fails when a request fixture is missing here.
pub(super) const REQUESTS: &[&str] = &[
    include_str!("../../../loopflow-execution/tests/fixtures/dto/server/session_restart.json"),
    include_str!(
        "../../../loopflow-execution/tests/fixtures/dto/server/workspace_shell_start.json"
    ),
    include_str!(
        "../../../loopflow-execution/tests/fixtures/dto/server/workspace_shell_attach.json"
    ),
    include_str!(
        "../../../loopflow-execution/tests/fixtures/dto/server/workspace_shell_close.json"
    ),
    include_str!("../../../loopflow-execution/tests/fixtures/dto/server/creation_get.json"),
    include_str!("../../../loopflow-execution/tests/fixtures/dto/server/workspace_diff.json"),
    include_str!("../../../loopflow-execution/tests/fixtures/dto/server/workspace_changes.json"),
    include_str!("../../../loopflow-execution/tests/fixtures/dto/server/work_link_ls.json"),
    include_str!("../../../loopflow-execution/tests/fixtures/dto/server/workspace_ls.json"),
    include_str!("../../../loopflow-execution/tests/fixtures/dto/server/workspace_file_read.json"),
    include_str!("../../../loopflow-execution/tests/fixtures/dto/server/workspace_files_ls.json"),
    include_str!("../../../loopflow-execution/tests/fixtures/dto/server/workspace_files_find.json"),
    include_str!("../../../loopflow-execution/tests/fixtures/dto/server/workspace_files_grep.json"),
    include_str!(
        "../../../loopflow-execution/tests/fixtures/dto/server/workspace_files_symbols.json"
    ),
    include_str!(
        "../../../loopflow-execution/tests/fixtures/dto/server/workspace_files_watch.json"
    ),
    include_str!("../../../loopflow-execution/tests/fixtures/dto/server/run_ls.json"),
    include_str!("../../../loopflow-execution/tests/fixtures/dto/server/session_ls.json"),
    include_str!("../../../loopflow-execution/tests/fixtures/dto/server/config_catalog.json"),
    include_str!("../../../loopflow-execution/tests/fixtures/dto/server/config_get.json"),
    include_str!("../../../loopflow-execution/tests/fixtures/dto/server/config_scope.json"),
    include_str!("../../../loopflow-execution/tests/fixtures/dto/server/config_preview.json"),
    include_str!("../../../loopflow-execution/tests/fixtures/dto/server/config_promote.json"),
    include_str!("../../../loopflow-execution/tests/fixtures/dto/server/machine_ls.json"),
    include_str!("../../../loopflow-execution/tests/fixtures/dto/server/repo_tracker.json"),
    include_str!("../../../loopflow-execution/tests/fixtures/dto/server/work_link_resolve.json"),
    include_str!("../../../loopflow-execution/tests/fixtures/dto/server/repo_path.json"),
    include_str!("../../../loopflow-execution/tests/fixtures/dto/server/machine_doctor.json"),
    include_str!("../../../loopflow-execution/tests/fixtures/dto/server/machine_file_access.json"),
    include_str!("../../../loopflow-execution/tests/fixtures/dto/server/run_pause.json"),
    include_str!("../../../loopflow-execution/tests/fixtures/dto/server/run_continue.json"),
    include_str!("../../../loopflow-execution/tests/fixtures/dto/server/work_link_add.json"),
    include_str!("../../../loopflow-execution/tests/fixtures/dto/server/work_link_rm.json"),
    include_str!("../../../loopflow-execution/tests/fixtures/dto/server/work_link_sync.json"),
    include_str!("../../../loopflow-execution/tests/fixtures/dto/server/session_rename.json"),
    include_str!("../../../loopflow-execution/tests/fixtures/dto/server/session_bind.json"),
    include_str!("../../../loopflow-execution/tests/fixtures/dto/server/workspace_commit.json"),
    include_str!("../../../loopflow-execution/tests/fixtures/dto/server/workspace_file_save.json"),
    include_str!("../../../loopflow-execution/tests/fixtures/dto/server/config_unset.json"),
    include_str!("../../../loopflow-execution/tests/fixtures/dto/server/config_edit.json"),
    include_str!("../../../loopflow-execution/tests/fixtures/dto/server/config_theme.json"),
    include_str!("../../../loopflow-execution/tests/fixtures/dto/server/page_url.json"),
    include_str!("../../../loopflow-execution/tests/fixtures/dto/server/plan_apply.json"),
    include_str!("../../../loopflow-execution/tests/fixtures/dto/server/plan_changes.json"),
    include_str!("../../../loopflow-execution/tests/fixtures/dto/server/plan_tracker.json"),
    include_str!("../../../loopflow-execution/tests/fixtures/dto/server/plan_watch.json"),
    include_str!("../../../loopflow-execution/tests/fixtures/dto/server/plan_replica.json"),
    include_str!("../../../loopflow-execution/tests/fixtures/dto/server/repo_checkout.json"),
    include_str!("../../../loopflow-execution/tests/fixtures/dto/server/rental_end.json"),
    include_str!("../../../loopflow-execution/tests/fixtures/dto/server/harness_catalog.json"),
    include_str!("../../../loopflow-execution/tests/fixtures/dto/server/plan_sync.json"),
    include_str!("../../../loopflow-execution/tests/fixtures/dto/server/tracker_sync_claim.json"),
    include_str!("../../../loopflow-execution/tests/fixtures/dto/server/tracker_sync.json"),
    include_str!("../../../loopflow-execution/tests/fixtures/dto/server/rental_rent.json"),
    include_str!("../../../loopflow-execution/tests/fixtures/dto/server/rental_place.json"),
    include_str!("../../../loopflow-execution/tests/fixtures/dto/server/rental_route.json"),
    include_str!("../../../loopflow-execution/tests/fixtures/dto/server/memory_list.json"),
    include_str!("../../../loopflow-execution/tests/fixtures/dto/server/memory_add.json"),
    include_str!("../../../loopflow-execution/tests/fixtures/dto/server/memory_edit.json"),
    include_str!("../../../loopflow-execution/tests/fixtures/dto/server/memory_promote.json"),
    include_str!("../../../loopflow-execution/tests/fixtures/dto/server/memory_retire.json"),
    include_str!("../../../loopflow-execution/tests/fixtures/dto/server/performance_write.json"),
    include_str!("../../../loopflow-execution/tests/fixtures/dto/server/performance_read.json"),
    include_str!("../../../loopflow-execution/tests/fixtures/dto/server/attach.json"),
    include_str!("../../../loopflow-execution/tests/fixtures/dto/server/configuration.json"),
    include_str!("../../../loopflow-execution/tests/fixtures/dto/server/flow_run.json"),
    include_str!("../../../loopflow-execution/tests/fixtures/dto/server/workspace_sync.json"),
    include_str!("../../../loopflow-execution/tests/fixtures/dto/server/config_show.json"),
    include_str!("../../../loopflow-execution/tests/fixtures/dto/server/config_explain.json"),
    include_str!("../../../loopflow-execution/tests/fixtures/dto/server/config_routes.json"),
    include_str!("../../../loopflow-execution/tests/fixtures/dto/server/config_prefer.json"),
    include_str!("../../../loopflow-execution/tests/fixtures/dto/server/skill_show.json"),
    include_str!("../../../loopflow-execution/tests/fixtures/dto/server/skill_customize.json"),
    include_str!("../../../loopflow-execution/tests/fixtures/dto/server/flow_ls.json"),
    include_str!("../../../loopflow-execution/tests/fixtures/dto/server/flow_show.json"),
    include_str!("../../../loopflow-execution/tests/fixtures/dto/server/flow_customize.json"),
    include_str!("../../../loopflow-execution/tests/fixtures/dto/server/memory_budget.json"),
    include_str!("../../../loopflow-execution/tests/fixtures/dto/server/server_status.json"),
    include_str!("../../../loopflow-execution/tests/fixtures/dto/server/repo_ci.json"),
    include_str!("../../../loopflow-execution/tests/fixtures/dto/server/steer_send.json"),
    include_str!("../../../loopflow-execution/tests/fixtures/dto/server/steer_retract.json"),
    include_str!("../../../loopflow-execution/tests/fixtures/dto/server/run_answer.json"),
    include_str!("../../../loopflow-execution/tests/fixtures/dto/server/checkpoint_get.json"),
    include_str!("../../../loopflow-execution/tests/fixtures/dto/server/work_attend.json"),
    include_str!("../../../loopflow-execution/tests/fixtures/dto/server/work_auto.json"),
    include_str!("../../../loopflow-execution/tests/fixtures/dto/server/work_ls.json"),
    include_str!("../../../loopflow-execution/tests/fixtures/dto/server/work_abandon.json"),
    include_str!(
        "../../../loopflow-execution/tests/fixtures/dto/server/work_abandon_children.json"
    ),
    include_str!("../../../loopflow-execution/tests/fixtures/dto/server/work_claim.json"),
    include_str!("../../../loopflow-execution/tests/fixtures/dto/server/work_complete.json"),
    include_str!(
        "../../../loopflow-execution/tests/fixtures/dto/server/work_complete_children.json"
    ),
    include_str!("../../../loopflow-execution/tests/fixtures/dto/server/work_create.json"),
    include_str!("../../../loopflow-execution/tests/fixtures/dto/server/work_move.json"),
    include_str!("../../../loopflow-execution/tests/fixtures/dto/server/work_reopen.json"),
    include_str!("../../../loopflow-execution/tests/fixtures/dto/server/work_unassign.json"),
    include_str!("../../../loopflow-execution/tests/fixtures/dto/server/work_update.json"),
    include_str!("../../../loopflow-execution/tests/fixtures/dto/server/run_show.json"),
    include_str!("../../../loopflow-execution/tests/fixtures/dto/server/machine_state.json"),
    include_str!(
        "../../../loopflow-execution/tests/fixtures/dto/server/machines_state_request.json"
    ),
    include_str!("../../../loopflow-execution/tests/fixtures/dto/server/session_boundary.json"),
    include_str!("../../../loopflow-execution/tests/fixtures/dto/server/session_steers.json"),
    include_str!("../../../loopflow-execution/tests/fixtures/dto/server/steer_get.json"),
    include_str!("../../../loopflow-execution/tests/fixtures/dto/server/steer_preview.json"),
    include_str!("../../../loopflow-execution/tests/fixtures/dto/server/session_show.json"),
    include_str!("../../../loopflow-execution/tests/fixtures/dto/server/session_status.json"),
    include_str!("../../../loopflow-execution/tests/fixtures/dto/server/skill_list.json"),
    include_str!("../../../loopflow-execution/tests/fixtures/dto/server/skill_run.json"),
    include_str!("../../../loopflow-execution/tests/fixtures/dto/server/machine_request.json"),
    include_str!("../../../loopflow-execution/tests/fixtures/dto/server/run_admit.json"),
    include_str!("../../../loopflow-execution/tests/fixtures/dto/server/work_show.json"),
    include_str!("../../../loopflow-execution/tests/fixtures/dto/server/usage_report.json"),
    include_str!("../../../loopflow-execution/tests/fixtures/dto/server/repositories_get.json"),
    include_str!("../../../loopflow-execution/tests/fixtures/dto/server/repositories_set.json"),
    include_str!(
        "../../../loopflow-execution/tests/fixtures/dto/server/repositories_set_relocate.json"
    ),
    include_str!("../../../loopflow-execution/tests/fixtures/dto/server/usage_repositories.json"),
    include_str!("../../../loopflow-execution/tests/fixtures/dto/server/configure_remote.json"),
    include_str!(
        "../../../loopflow-execution/tests/fixtures/dto/server/mobile_status_request.json"
    ),
    include_str!("../../../loopflow-execution/tests/fixtures/dto/server/server_diagnostics.json"),
    include_str!("../../../loopflow-execution/tests/fixtures/dto/server/session_transcript.json"),
    include_str!("../../../loopflow-execution/tests/fixtures/dto/server/session_continuity.json"),
    include_str!("../../../loopflow-execution/tests/fixtures/dto/server/session_live_tail.json"),
    include_str!("../../../loopflow-execution/tests/fixtures/dto/server/session_turn_diffs.json"),
    include_str!("../../../loopflow-execution/tests/fixtures/dto/server/session_turn_changes.json"),
    include_str!("../../../loopflow-execution/tests/fixtures/dto/server/session_turn_patch.json"),
    include_str!("../../../loopflow-execution/tests/fixtures/dto/server/session_turn_file.json"),
    include_str!("../../../loopflow-execution/tests/fixtures/dto/server/session_turn_fork.json"),
    include_str!("../../../loopflow-execution/tests/fixtures/dto/server/work_review.json"),
    include_str!("../../../loopflow-execution/tests/fixtures/dto/server/work_review_page.json"),
    include_str!("../../../loopflow-execution/tests/fixtures/dto/server/work_review_pr.json"),
    include_str!("../../../loopflow-execution/tests/fixtures/dto/server/work_completion.json"),
    include_str!("../../../loopflow-execution/tests/fixtures/dto/server/work_proof.json"),
    include_str!("../../../loopflow-execution/tests/fixtures/dto/server/session_image_save.json"),
    include_str!("../../../loopflow-execution/tests/fixtures/dto/server/session_draft_set.json"),
    include_str!("../../../loopflow-execution/tests/fixtures/dto/server/session_draft_claim.json"),
    include_str!(
        "../../../loopflow-execution/tests/fixtures/dto/server/session_reading_handoff.json"
    ),
    include_str!(
        "../../../loopflow-execution/tests/fixtures/dto/server/session_transcript_chunk.json"
    ),
    include_str!("../../../loopflow-execution/tests/fixtures/dto/server/session_open.json"),
    include_str!("../../../loopflow-execution/tests/fixtures/dto/server/upload.json"),
];

/// Recorded answers and the operation each answers. A new `response`
/// fixture must be named here; subscriptions answer null.
const RESPONSES: &[(&str, &str, &str)] = &[
    ("tracker_sync_claim_answer","tracker.sync",include_str!("../../../loopflow-execution/tests/fixtures/dto/server/tracker_sync_claim_answer.json")),
    ("tracker_sync_answer","tracker.sync",include_str!("../../../loopflow-execution/tests/fixtures/dto/server/tracker_sync_answer.json")),
    (
        "task_running",
        "run.continue",
        include_str!("../../../loopflow-execution/tests/fixtures/dto/server/task_running.json"),
    ),
    (
        "harness_catalog_answer",
        "harness.catalog",
        include_str!("../../../loopflow-execution/tests/fixtures/dto/server/harness_catalog_answer.json"),
    ),
    (
        "session_restart_answer",
        "session.restart",
        include_str!("../../../loopflow-execution/tests/fixtures/dto/server/session_restart_answer.json"),
    ),
    (
        "session_turn_forked",
        "session.turn_fork",
        include_str!(
            "../../../loopflow-execution/tests/fixtures/dto/server/session_turn_forked.json"
        ),
    ),
    (
        "session_turn_diffs_answer",
        "session.turn_diffs",
        include_str!("../../../loopflow-execution/tests/fixtures/dto/server/session_turn_diffs_answer.json"),
    ),
    (
        "session_turn_changes_answer",
        "session.turn_changes",
        include_str!("../../../loopflow-execution/tests/fixtures/dto/server/session_turn_changes_answer.json"),
    ),
    (
        "session_turn_patch_answer",
        "session.turn_patch",
        include_str!("../../../loopflow-execution/tests/fixtures/dto/server/session_turn_patch_answer.json"),
    ),
    (
        "work_review_pr_answer",
        "work.review.pr",
        include_str!("../../../loopflow-execution/tests/fixtures/dto/server/work_review_pr_answer.json"),
    ),
    (
        "work_review_page_answer",
        "work.review.page",
        include_str!("../../../loopflow-execution/tests/fixtures/dto/server/work_review_page_answer.json"),
    ),
    (
        "work_completion_answer",
        "work.completion",
        include_str!("../../../loopflow-execution/tests/fixtures/dto/server/work_completion_answer.json"),
    ),
    (
        "work_proof_answer",
        "work.proof",
        include_str!("../../../loopflow-execution/tests/fixtures/dto/server/work_proof_answer.json"),
    ),
    (
        "session_image_save_answer",
        "session.image.save",
        include_str!("../../../loopflow-execution/tests/fixtures/dto/server/session_image_save_answer.json"),
    ),
    (
        "session_live_tail_answer",
        "session.live_tail",
        include_str!("../../../loopflow-execution/tests/fixtures/dto/server/session_live_tail_answer.json"),
    ),
    (
        "session_continuity_answer",
        "session.continuity",
        include_str!("../../../loopflow-execution/tests/fixtures/dto/server/session_continuity_answer.json"),
    ),
    (
        "session_draft_set_answer",
        "session.draft.set",
        include_str!("../../../loopflow-execution/tests/fixtures/dto/server/session_draft_set_answer.json"),
    ),
    (
        "session_draft_claim_answer",
        "session.draft.claim",
        include_str!("../../../loopflow-execution/tests/fixtures/dto/server/session_draft_claim_answer.json"),
    ),
    (
        "session_reading_handoff_answer",
        "session.reading.handoff",
        include_str!("../../../loopflow-execution/tests/fixtures/dto/server/session_reading_handoff_answer.json"),
    ),
    (
        "session_transcript_answer",
        "session.transcript",
        include_str!("../../../loopflow-execution/tests/fixtures/dto/server/session_transcript_answer.json"),
    ),
    (
        "session_transcript_chunk_answer",
        "session.transcript.chunk",
        include_str!("../../../loopflow-execution/tests/fixtures/dto/server/session_transcript_chunk_answer.json"),
    ),
    (
        "work_detail",
        "work.show",
        include_str!("../../../loopflow-execution/tests/fixtures/dto/server/work_detail.json"),
    ),
    (
        "repositories_get_answer",
        "repositories.get",
        include_str!("../../../loopflow-execution/tests/fixtures/dto/server/repositories_get_answer.json"),
    ),
    (
        "repositories_set_answer",
        "repositories.set",
        include_str!("../../../loopflow-execution/tests/fixtures/dto/server/repositories_set_answer.json"),
    ),
    (
        "usage_repositories_answer",
        "usage.repositories",
        include_str!("../../../loopflow-execution/tests/fixtures/dto/server/usage_repositories_answer.json"),
    ),
    (
        "usage_report",
        "usage.report",
        include_str!("../../../../tests/fixtures/dto/contract_usage_report.json"),
    ),
    (
        "run_admitted",
        "run.admit",
        include_str!("../../../loopflow-execution/tests/fixtures/dto/server/run_admitted.json"),
    ),
    (
        "rental_rented",
        "rental.rent",
        include_str!("../../../loopflow-execution/tests/fixtures/dto/server/rental_rented.json"),
    ),
    (
        "rental_routed",
        "rental.route",
        include_str!("../../../loopflow-execution/tests/fixtures/dto/server/rental_routed.json"),
    ),
    (
        "memory_reading",
        "memory.ls",
        include_str!("../../../loopflow-execution/tests/fixtures/dto/server/memory_reading.json"),
    ),
    (
        "memory_saved",
        "memory.add",
        include_str!("../../../loopflow-execution/tests/fixtures/dto/server/memory_saved.json"),
    ),
    (
        "checkout_committed",
        "workspace.commit",
        include_str!(
            "../../../loopflow-execution/tests/fixtures/dto/server/checkout_committed.json"
        ),
    ),
    (
        "checkout_sync_planned",
        "workspace.sync",
        include_str!(
            "../../../loopflow-execution/tests/fixtures/dto/server/checkout_sync_planned.json"
        ),
    ),
    (
        "checkout_syncing",
        "workspace.sync",
        include_str!("../../../loopflow-execution/tests/fixtures/dto/server/checkout_syncing.json"),
    ),
    (
        "launched",
        "flow.run",
        include_str!("../../../loopflow-execution/tests/fixtures/dto/server/launched.json"),
    ),
    (
        "attached",
        "session.attach",
        include_str!("../../../loopflow-execution/tests/fixtures/dto/server/attached.json"),
    ),
    (
        "session_started",
        "session.open",
        include_str!("../../../loopflow-execution/tests/fixtures/dto/server/session_started.json"),
    ),
    (
        "repo_ci_report",
        "repo.ci",
        include_str!("../../../loopflow-execution/tests/fixtures/dto/server/repo_ci_report.json"),
    ),
    (
        "response",
        "session.rename",
        include_str!("../../../loopflow-execution/tests/fixtures/dto/server/response.json"),
    ),
    (
        "session_boundary_answer",
        "session.boundary",
        include_str!(
            "../../../loopflow-execution/tests/fixtures/dto/server/session_boundary_answer.json"
        ),
    ),
    (
        "steer_sent",
        "steer.send",
        include_str!("../../../loopflow-execution/tests/fixtures/dto/server/steer_sent.json"),
    ),
    (
        "session_got",
        "session.show",
        include_str!("../../../loopflow-execution/tests/fixtures/dto/server/session_got.json"),
    ),
    (
        "steer_got",
        "steer.get",
        include_str!("../../../loopflow-execution/tests/fixtures/dto/server/steer_got.json"),
    ),
    (
        "steer_previewed",
        "steer.preview",
        include_str!("../../../loopflow-execution/tests/fixtures/dto/server/steer_previewed.json"),
    ),
    (
        "steer_retracted",
        "steer.retract",
        include_str!("../../../loopflow-execution/tests/fixtures/dto/server/steer_retracted.json"),
    ),
    (
        "checkpoint_replied",
        "run.answer",
        include_str!("../../../loopflow-execution/tests/fixtures/dto/server/checkpoint_replied.json"),
    ),
    (
        "checkpoint_got",
        "checkpoint.get",
        include_str!("../../../loopflow-execution/tests/fixtures/dto/server/checkpoint_got.json"),
    ),
    (
        "work_tree_result",
        "work.ls",
        include_str!("../../../loopflow-execution/tests/fixtures/dto/server/work_tree_result.json"),
    ),
    (
        "work_attended",
        "work.attend",
        include_str!("../../../loopflow-execution/tests/fixtures/dto/server/work_attended.json"),
    ),
    (
        "work_auto_answered",
        "work.auto",
        include_str!("../../../loopflow-execution/tests/fixtures/dto/server/work_auto_answered.json"),
    ),
    (
        "machine_stated",
        "machine.state",
        include_str!("../../../loopflow-execution/tests/fixtures/dto/server/machine_stated.json"),
    ),
    (
        "machines_stated",
        "machines.state",
        include_str!("../../../loopflow-execution/tests/fixtures/dto/server/machines_stated.json"),
    ),
    (
        "run_got",
        "run.show",
        include_str!("../../../loopflow-execution/tests/fixtures/dto/server/run_got.json"),
    ),
    (
        "skill_entries",
        "skill.ls",
        include_str!("../../../loopflow-execution/tests/fixtures/dto/server/skill_entries.json"),
    ),
    (
        "ticket_reply",
        "request.upload",
        include_str!("../../../loopflow-execution/tests/fixtures/dto/server/ticket_reply.json"),
    ),
    (
        "mobile_status",
        "server.mobile.status",
        include_str!("../../../loopflow-execution/tests/fixtures/dto/server/mobile_status.json"),
    ),
    (
        "server_diagnostics_answer",
        "server.diagnostics",
        include_str!(
            "../../../loopflow-execution/tests/fixtures/dto/server/server_diagnostics_answer.json"
        ),
    ),
    (
        "remote",
        "server.mobile.configure",
        include_str!("../../../loopflow-execution/tests/fixtures/dto/server/remote.json"),
    ),
];

/// What bare `lf server describe` prints.
pub fn summary() -> String {
    let schema = describe();
    let count = |name: &str| {
        schema["$defs"][name]["oneOf"]
            .as_array()
            .expect("an operation enum is a oneOf of its kinds")
            .len()
    };
    let reasons = schema["$defs"]["CloseReason"]["oneOf"]
        .as_array()
        .expect("close reasons are a oneOf of string constants")
        .iter()
        .map(|reason| reason["const"].as_str().expect("reason is a string"))
        .collect::<Vec<_>>()
        .join(", ");
    let counted = |name: &str, one: &str, many: &str| match count(name) {
        1 => format!("1 {one}"),
        n => format!("{n} {many}"),
    };
    format!(
        "Server protocol revision {REVISION} (oldest {MIN_REVISION}): {}, {}, {}. `--json` prints its JSON Schema. Terminal close (0x07): {reasons}.",
        counted("Read", "read", "reads"),
        counted("Write", "write", "writes"),
        counted("ServerOperation", "server operation", "server operations"),
    )
}

/// A bare `time::OffsetDateTime` as its serde writes it: year, ordinal day,
/// hour, minute, second, nanosecond and the offset's hours, minutes and
/// seconds. A field that wants RFC 3339 says `time::serde::rfc3339`.
#[cfg(test)]
pub(crate) use loopflow_execution::store::TimeTuple;

pub use loopflow_execution::machine::schema::Untyped;

/// A result whose shape the request's own fields choose.
pub(crate) fn either<A: JsonSchema, B: JsonSchema>(generator: &mut SchemaGenerator) -> Schema {
    json_schema!({
        "anyOf": [generator.subschema_for::<A>(), generator.subschema_for::<B>()],
    })
}

#[cfg(test)]
mod tests {
    use std::collections::{BTreeMap, BTreeSet};
    use std::path::{Path, PathBuf};

    use serde_json::Value;

    use super::{describe, TimeTuple, REQUESTS, RESPONSES};
    use crate::lf::commands::{read::Read, write::Write};

    const REGENERATE: &str =
        "cargo run -p loopflow --bin lf -- server describe --json > tests/fixtures/dto/server_schema.json";

    fn fixtures_root() -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/dto")
    }

    fn fixtures() -> BTreeMap<String, Value> {
        std::fs::read_dir(
            Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("../loopflow-execution/tests/fixtures/dto/server"),
        )
        .unwrap()
        .map(|entry| {
            let path = entry.unwrap().path();
            let name = path.file_stem().unwrap().to_str().unwrap().to_owned();
            let raw = std::fs::read_to_string(&path).unwrap();
            (name, serde_json::from_str(&raw).unwrap())
        })
        .collect()
    }

    /// The arms of a tagged definition, by the value of their `tag`.
    fn arms(schema: &Value, definition: &str, tag: &str) -> BTreeMap<String, Value> {
        schema["$defs"][definition]["oneOf"]
            .as_array()
            .unwrap_or_else(|| panic!("{definition} has no arms"))
            .iter()
            .map(|arm| {
                let name = arm["properties"][tag]["const"].as_str();
                let name = name.unwrap_or_else(|| panic!("{definition} arm has no {tag}: {arm}"));
                (name.to_owned(), arm.clone())
            })
            .collect()
    }

    fn operations(schema: &Value) -> BTreeMap<String, Value> {
        ["ServerOperation", "Read", "Write", "MeasuredOperation"]
            .into_iter()
            .flat_map(|definition| arms(schema, definition, "kind"))
            .collect()
    }

    /// `subschema` resolved against the document's definitions.
    fn validator(schema: &Value, subschema: &Value) -> jsonschema::Validator {
        let mut document = subschema.clone();
        document["$defs"] = schema["$defs"].clone();
        jsonschema::draft202012::new(&document).unwrap()
    }

    fn violations(validator: &jsonschema::Validator, value: &Value) -> Vec<String> {
        validator
            .iter_errors(value)
            .map(|error| format!("{}: {error}", error.instance_path()))
            .collect()
    }

    #[test]
    fn error_requires_text_in_at_least_one_field() {
        let schema = describe();
        let error = validator(&schema, &arms(&schema, "ServerMessage", "type")["error"]);
        let mut frame = fixtures()["error"].clone();
        frame["sentence"] = Value::Null;
        assert!(!error.is_valid(&frame));
        frame["machine"] = "database is locked".into();
        assert!(error.is_valid(&frame));
    }

    #[test]
    fn every_fixture_validates_against_its_definition() {
        let schema = describe();
        let messages = [
            arms(&schema, "ClientMessage", "type"),
            arms(&schema, "ServerMessage", "type"),
        ];
        let mut failed = BTreeMap::new();
        for (name, fixture) in fixtures() {
            let kind = fixture["type"].as_str().unwrap_or_default();
            // The pre-hello probes share their names with their answers.
            let reports: Vec<_> = messages
                .iter()
                .filter_map(|arms| arms.get(kind))
                .map(|arm| violations(&validator(&schema, arm), &fixture))
                .collect();
            assert!(
                !reports.is_empty(),
                "fixture {name} has no definition: type {kind:?}"
            );
            if reports.iter().all(|report| !report.is_empty()) {
                failed.insert(name, reports);
            }
        }
        assert!(failed.is_empty(), "{failed:#?}");
    }

    #[test]
    fn every_response_fixture_validates_against_its_operations_result() {
        let schema = describe();
        let operations = operations(&schema);
        let responses: BTreeMap<_, _> = RESPONSES
            .iter()
            .map(|(name, kind, _)| (*name, *kind))
            .collect();
        let mut failed = BTreeMap::new();
        for (name, fixture) in fixtures() {
            if fixture["type"] != "response" {
                continue;
            }
            let kind = responses.get(name.as_str());
            let kind =
                kind.unwrap_or_else(|| panic!("response fixture {name} is not in RESPONSES"));
            let result = &operations[*kind]["x-result"];
            let report = violations(&validator(&schema, result), &fixture["result"]);
            if !report.is_empty() {
                failed.insert(format!("{name} as {kind}"), report);
            }
        }
        assert!(failed.is_empty(), "{failed:#?}");
    }

    #[test]
    fn a_memory_reading_requires_selected_and_hub_even_when_null() {
        let schema = describe();
        let read = &operations(&schema)["memory.ls"]["x-result"];
        let validator = validator(&schema, read);
        let reading = serde_json::json!({
            "selected": null,
            "entries": [],
            "hub": null,
            "plan_error": null,
        });
        assert!(validator.is_valid(&reading));
        for key in ["selected", "hub"] {
            let mut incomplete = reading.clone();
            incomplete.as_object_mut().unwrap().remove(key);
            assert!(!validator.is_valid(&incomplete), "{key} is required");
        }
    }

    #[test]
    fn live_tail_request_uses_work_and_machine_selectors() {
        use crate::server::wire::ClientMessage;

        let fixture = fixtures().remove("session_live_tail").unwrap();
        let request: ClientMessage = serde_json::from_value(fixture.clone()).unwrap();
        assert_eq!(serde_json::to_value(request).unwrap(), fixture);

        let schema = describe();
        let operation = &operations(&schema)["session.live_tail"];
        let properties: BTreeSet<_> = operation["properties"]
            .as_object()
            .unwrap()
            .keys()
            .map(String::as_str)
            .collect();
        assert_eq!(
            properties,
            BTreeSet::from(["kind", "machine", "session_id", "work_id"])
        );
        let validator = validator(&schema, operation);

        let mut legacy = fixture.clone();
        legacy["operation"]["task"] = serde_json::Value::Null;
        assert!(!validator.is_valid(&legacy["operation"]));
        assert!(serde_json::from_value::<ClientMessage>(legacy).is_err());

        for key in ["work_id", "machine"] {
            let mut incomplete = fixture.clone();
            incomplete["operation"].as_object_mut().unwrap().remove(key);
            assert!(
                !validator.is_valid(&incomplete["operation"]),
                "{key} is required"
            );
            assert!(
                serde_json::from_value::<ClientMessage>(incomplete).is_err(),
                "{key} is required"
            );
        }
    }

    #[test]
    fn a_memory_entry_requires_its_nullable_fields_and_names_its_owner() {
        use loopflow_storage::sqlite::work_memories::MemoryEntry;

        let fixtures = fixtures();
        let entries = &fixtures["memory_reading"]["result"]["entries"];
        let read: Vec<MemoryEntry> = serde_json::from_value(entries.clone()).unwrap();
        assert_eq!(
            read[0].owner.as_str(),
            "task_11111111111111111111111111111111"
        );
        assert_eq!(read[0].owner_name, "LOO-1");
        assert!(read[1].owner.to_repository_id().is_some());
        assert_eq!(&serde_json::to_value(&read).unwrap(), entries);
        let mut incomplete = entries[0].clone();
        incomplete.as_object_mut().unwrap().remove("retired_at");
        assert!(serde_json::from_value::<MemoryEntry>(incomplete).is_err());
    }

    #[test]
    fn every_recorded_exchange_is_an_example() {
        for (name, fixture) in fixtures() {
            let embedded = match fixture["type"].as_str() {
                Some("request") => REQUESTS
                    .iter()
                    .any(|text| serde_json::from_str::<Value>(text).unwrap() == fixture),
                Some("response") => RESPONSES.iter().any(|(listed, _, _)| *listed == name),
                _ => true,
            };
            assert!(embedded, "{name} is not embedded in server::schema");
        }
    }

    #[test]
    fn machine_file_access_round_trips_and_accepts_null_off_macos() {
        use crate::server::wire::ClientMessage;

        let fixture = fixtures().remove("machine_file_access").unwrap();
        let request: ClientMessage = serde_json::from_value(fixture.clone()).unwrap();
        assert_eq!(serde_json::to_value(request).unwrap(), fixture);

        let schema = describe();
        let operation = &operations(&schema)["machine.file_access"];
        assert_eq!(operation["x-subscribable"], false);
        let result = validator(&schema, &operation["x-result"]);
        assert!(result.is_valid(&Value::Null));
        let cases: Vec<Value> = serde_json::from_str(include_str!(
            "../../../../tests/fixtures/dto/contract_file_access.json"
        ))
        .unwrap();
        for access in cases {
            assert!(result.is_valid(&access), "{access}");
        }
    }

    #[test]
    fn work_abandon_returns_the_cleanup_outcome() {
        let schema = describe();
        let result = validator(&schema, &operations(&schema)["work.abandon"]["x-result"]);
        let cases: Value = serde_json::from_str(include_str!(
            "../../../../tests/fixtures/dto/abandon_outcome.json"
        ))
        .unwrap();
        for case in ["cleaned", "retained"] {
            assert!(result.is_valid(&cases[case]));
        }
        assert!(!result.is_valid(&serde_json::json!({"label": "LOO-19"})));
        assert!(!result.is_valid(&serde_json::json!({"label": "LOO-19", "cleaned": false})));
    }

    #[test]
    fn legacy_repository_requests_serialize_with_canonical_methods() {
        use crate::server::wire::ClientMessage;

        let fixtures = fixtures();
        for (name, alias) in [
            ("repositories_get", "portfolio.get"),
            ("repositories_set", "portfolio.set"),
        ] {
            let mut legacy = fixtures[name].clone();
            legacy["operation"]["kind"] = alias.into();
            let request: ClientMessage = serde_json::from_value(legacy).unwrap();
            assert_eq!(serde_json::to_value(request).unwrap(), fixtures[name]);
        }
    }

    #[test]
    fn machine_pins_and_handoff_fields_round_trip_and_require_keys() {
        use crate::server::wire::ClientMessage;

        let mut fixtures = fixtures();
        for (name, fields) in [
            (
                "workspace_changes",
                &["workspace_id", "machine", "base", "head"][..],
            ),
            (
                "workspace_diff",
                &["workspace_id", "machine", "base", "head", "path", "draft"][..],
            ),
            (
                "session_turn_changes",
                &[
                    "session_id",
                    "work_id",
                    "machine",
                    "before_oid",
                    "after_oid",
                ][..],
            ),
            (
                "session_turn_patch",
                &[
                    "session_id",
                    "work_id",
                    "machine",
                    "before_oid",
                    "after_oid",
                    "path",
                ][..],
            ),
            (
                "session_turn_file",
                &[
                    "session_id",
                    "work_id",
                    "machine",
                    "before_oid",
                    "after_oid",
                    "side",
                    "path",
                    "max_bytes",
                ][..],
            ),
            ("session_open", &["work_id", "machine", "take_over"][..]),
            ("checkpoint_get", &["work_id", "machine"][..]),
            ("harness_catalog", &["work_id", "machine"][..]),
            ("creation_get", &["work_id", "machine"][..]),
            ("repositories_set", &["machine"][..]),
            ("repositories_set_relocate", &["machine"][..]),
            (
                "session_reading_handoff",
                &["machine", "draft", "expected_draft_revision"][..],
            ),
        ] {
            let mut fixture = fixtures.remove(name).unwrap();
            let request: ClientMessage = serde_json::from_value(fixture.clone()).unwrap();
            assert_eq!(serde_json::to_value(request).unwrap(), fixture);
            for field in fields {
                let mut missing = fixture.clone();
                missing["operation"].as_object_mut().unwrap().remove(*field);
                assert!(
                    serde_json::from_value::<ClientMessage>(missing).is_err(),
                    "{name} requires {field}"
                );
            }
            if fields.contains(&"work_id") {
                fixture["operation"]["work_id"] = "LOO-1".into();
                assert!(
                    serde_json::from_value::<ClientMessage>(fixture).is_err(),
                    "{name} accepts a selector"
                );
            }
        }
    }

    #[test]
    fn repo_path_requires_a_repository_id() {
        use crate::server::wire::ClientMessage;

        let mut fixture = fixtures().remove("repo_path").unwrap();
        let request: ClientMessage = serde_json::from_value(fixture.clone()).unwrap();
        assert_eq!(serde_json::to_value(request).unwrap(), fixture);
        fixture["operation"]["id"] = "github.com/acme/app".into();
        assert!(serde_json::from_value::<ClientMessage>(fixture).is_err());
    }

    #[test]
    fn tracker_claim_and_rental_place_require_work_ids() {
        use crate::server::wire::ClientMessage;

        let mut fixtures = fixtures();
        for (name, path) in [
            ("tracker_sync_claim", "/operation/target/work_id"),
            ("rental_place", "/operation/work_id"),
        ] {
            let mut fixture = fixtures.remove(name).unwrap();
            let request: ClientMessage = serde_json::from_value(fixture.clone()).unwrap();
            assert_eq!(serde_json::to_value(request).unwrap(), fixture);
            *fixture.pointer_mut(path).unwrap() = "LOO-1".into();
            assert!(
                serde_json::from_value::<ClientMessage>(fixture).is_err(),
                "{name}"
            );
        }
    }

    #[test]
    fn turn_fork_round_trips_the_work_id_and_rejects_the_display_identifier() {
        use loopflow_execution::ops::turn_fork::TurnFork;

        let mut result = fixtures().remove("session_turn_forked").unwrap()["result"].take();
        let fork: TurnFork = serde_json::from_value(result.clone()).unwrap();
        assert_eq!(serde_json::to_value(&fork).unwrap(), result);
        result["work"] = fork.identifier.into();
        assert!(serde_json::from_value::<TurnFork>(result).is_err());
    }

    #[test]
    fn turn_patch_requires_only_the_computed_fields() {
        use loopflow_model::contract::SessionTurnPatch;
        let fixture = fixtures().remove("session_turn_patch_answer").unwrap();
        let mut result = fixture["result"].clone();
        let patch: SessionTurnPatch = serde_json::from_value(result.clone()).unwrap();
        assert_eq!(serde_json::to_value(patch).unwrap(), result);
        for field in ["patch", "binary", "truncated"] {
            let mut missing = result.clone();
            missing.as_object_mut().unwrap().remove(field);
            assert!(serde_json::from_value::<SessionTurnPatch>(missing).is_err());
        }
        result["base_commit"] = "before".into();
        assert!(serde_json::from_value::<SessionTurnPatch>(result).is_err());
    }

    #[test]
    fn turn_files_require_explicit_rename_and_line_fields() {
        use loopflow_model::contract::SessionTurnFile;
        let fixture = fixtures().remove("session_turn_changes_answer").unwrap();
        let files: Vec<SessionTurnFile> =
            serde_json::from_value(fixture["result"].clone()).unwrap();
        assert_eq!(serde_json::to_value(&files).unwrap(), fixture["result"]);
        for field in ["old_path", "lines"] {
            let mut binary = fixture["result"][1].clone();
            binary.as_object_mut().unwrap().remove(field);
            assert!(serde_json::from_value::<SessionTurnFile>(binary).is_err());
        }
    }

    #[test]
    fn turn_diffs_round_trip_patch_and_skipped_receipts() {
        use loopflow_model::contract::SessionTurnDiff;

        let fixture = fixtures().remove("session_turn_diffs_answer").unwrap();
        let diffs: Vec<SessionTurnDiff> =
            serde_json::from_value(fixture["result"].clone()).unwrap();
        assert_eq!(serde_json::to_value(&diffs).unwrap(), fixture["result"]);
        assert!(diffs[0].turn.is_some());
        assert!(diffs[1].after_oid.is_none());
        let mut missing = fixture["result"][1].clone();
        missing.as_object_mut().unwrap().remove("after_oid");
        assert!(serde_json::from_value::<SessionTurnDiff>(missing).is_err());
    }

    #[test]
    fn both_endings_require_children_and_each_choice_requires_seen() {
        use crate::server::wire::ClientMessage;

        let examples = fixtures();
        for name in ["work_complete_children", "work_abandon_children"] {
            let mut request = examples[name].clone();
            for seen in [
                request["operation"]["children"]["seen"].clone(),
                Value::Null,
            ] {
                request["operation"]["children"]["seen"] = seen;
                let message: ClientMessage = serde_json::from_value(request.clone()).unwrap();
                assert_eq!(serde_json::to_value(message).unwrap(), request);
            }
            request["operation"]["children"]
                .as_object_mut()
                .unwrap()
                .remove("seen");
            assert!(serde_json::from_value::<ClientMessage>(request.clone()).is_err());
            request["operation"]["children"] = Value::Null;
            let message: ClientMessage = serde_json::from_value(request.clone()).unwrap();
            assert_eq!(serde_json::to_value(message).unwrap(), request);
            request["operation"]
                .as_object_mut()
                .unwrap()
                .remove("children");
            assert!(serde_json::from_value::<ClientMessage>(request).is_err());
        }
    }

    #[test]
    fn work_completion_round_trips_and_requires_a_destination_even_at_top_level() {
        use crate::server::wire::ClientMessage;
        use loopflow_model::contract::CompletionPreview;

        let examples = fixtures();
        let request: ClientMessage =
            serde_json::from_value(examples["work_completion"].clone()).unwrap();
        assert_eq!(
            serde_json::to_value(request).unwrap(),
            examples["work_completion"]
        );
        let mut missing = examples["work_completion"].clone();
        missing["operation"]
            .as_object_mut()
            .unwrap()
            .remove("ending");
        assert!(serde_json::from_value::<ClientMessage>(missing).is_err());
        let mut result = examples["work_completion_answer"]["result"].clone();
        let preview: CompletionPreview = serde_json::from_value(result.clone()).unwrap();
        assert_eq!(serde_json::to_value(preview).unwrap(), result);
        result["parents"][0]
            .as_object_mut()
            .unwrap()
            .remove("destination");
        assert!(serde_json::from_value::<CompletionPreview>(result).is_err());
    }

    #[test]
    fn work_proof_round_trips_partial_receipts() {
        use loopflow_model::contract::{ProofOutcome, WorkProof};

        let fixture = fixtures().remove("work_proof_answer").unwrap();
        let proof: WorkProof = serde_json::from_value(fixture["result"].clone()).unwrap();
        assert_eq!(serde_json::to_value(&proof).unwrap(), fixture["result"]);
        assert!(proof.receipts[0].stale_after_edits);
        assert_eq!(proof.receipts[1].outcome, ProofOutcome::Unknown);
        let mut missing = fixture["result"].clone();
        missing["receipts"][1]
            .as_object_mut()
            .unwrap()
            .remove("duration_ms");
        assert!(serde_json::from_value::<WorkProof>(missing).is_err());
    }

    #[test]
    fn every_operation_declares_what_it_answers() {
        let schema = describe();
        for (kind, operation) in operations(&schema) {
            assert!(
                operation.get("x-result").is_some(),
                "{kind} declares no result"
            );
        }
    }

    #[test]
    fn kinds_appear_exactly_as_on_the_wire() {
        let operations = operations(&describe());
        let wire = |value: Value| value["kind"].as_str().unwrap().to_owned();
        for kind in [
            wire(serde_json::to_value(Read::MachineDoctor {}).unwrap()),
            wire(
                serde_json::to_value(Write::WorkReopen {
                    work_id: loopflow_model::id::WorkId::parse(
                        "task_30115cfb3a8ecb51494082029703a1fa",
                    )
                    .unwrap(),
                })
                .unwrap(),
            ),
        ] {
            assert!(operations.contains_key(&kind), "{kind}");
        }
        let names: BTreeSet<_> = operations.keys().map(String::as_str).collect();
        assert!(names.is_superset(&BTreeSet::from(["work.create", "session.attach"])));
    }

    #[test]
    fn bare_time_serializes_as_its_described_tuple() {
        let wire = serde_json::to_value(time::OffsetDateTime::UNIX_EPOCH).unwrap();
        let tuple: TimeTuple = serde_json::from_value(wire).unwrap();
        assert_eq!(tuple, (1970, 1, 0, 0, 0, 0, 0, 0, 0));
    }

    /// The decoder refuses what the schema refuses: an unknown operation
    /// property, and a required nullable key left out. Every current operation
    /// has a recorded request, so none escapes.
    #[test]
    fn requests_decode_no_more_than_their_schema_admits() {
        use crate::server::wire::ClientMessage;

        let schema = describe();
        let operations = operations(&schema);
        let mut accepted = Vec::new();
        let mut recorded = BTreeSet::new();
        for (name, fixture) in fixtures() {
            if fixture["type"] != "request" {
                continue;
            }
            recorded.insert(fixture["operation"]["kind"].as_str().unwrap().to_owned());
            let decodes = |value: Value| serde_json::from_value::<ClientMessage>(value).is_ok();
            let kind = fixture["operation"]["kind"].as_str().unwrap();
            let arm = &operations[kind];
            let mut extra = fixture.clone();
            extra["operation"]["unknown_property"] = Value::Null;
            if decodes(extra) {
                accepted.push(format!("{name}: unknown property"));
            }
            for key in arm["required"].as_array().into_iter().flatten() {
                let key = key.as_str().unwrap();
                let nullable = validator(&schema, &arm["properties"][key]).is_valid(&Value::Null);
                if !nullable || fixture["operation"].get(key).is_none() {
                    continue;
                }
                let mut missing = fixture.clone();
                missing["operation"].as_object_mut().unwrap().remove(key);
                if decodes(missing) {
                    accepted.push(format!("{name}: missing {key}"));
                }
            }
        }
        assert!(accepted.is_empty(), "{accepted:#?}");
        let unrecorded: Vec<_> = super::catalog::CATALOG
            .iter()
            .filter(|spec| !recorded.contains(spec.kind))
            .map(|spec| spec.kind)
            .collect();
        assert!(unrecorded.is_empty(), "no recorded request: {unrecorded:?}");
    }

    /// A kind that takes a `machine` says how it routes by it, and one that
    /// routes has the field to route by.
    #[test]
    fn runs_matches_the_address_each_kind_takes() {
        use super::catalog::{self, Runs};
        let schema = super::describe();
        for (kind, arm) in operations(&schema) {
            let runs = catalog::spec(&kind).unwrap().runs;
            let takes = |key: &str| arm["properties"].get(key).is_some();
            // A Work or Session ID may also be the subject of a local command.
            // work.move and rental.route name destinations, checkpoint.get
            // and work.review read Work without following its owner.
            let (machine, work) = match runs {
                Runs::Here => (matches!(kind.as_str(), "work.move" | "rental.route"), None),
                Runs::AllMachines => (false, Some(false)),
                Runs::OnMachine => (
                    true,
                    Some(matches!(
                        kind.as_str(),
                        "checkpoint.get" | "work.review" | "work.review.page" | "work.review.pr"
                    )),
                ),
                Runs::OnHub | Runs::OnHolder => (false, Some(true)),
                Runs::OnSession | Runs::OnMachineOrWork | Runs::OnPinnedWork | Runs::OnWork => {
                    (true, Some(true))
                }
                Runs::OnSteerTarget => (true, Some(kind == "steer.send")),
            };
            assert_eq!(takes("machine"), machine, "{kind} runs {runs:?}");
            if let Some(work) = work {
                assert_eq!(takes("work_id"), work, "{kind} runs {runs:?}");
            }
            if runs != Runs::Here {
                assert_eq!(takes("target"), runs == Runs::OnSteerTarget, "{kind}");
            }
            if runs == Runs::OnSession {
                assert!(takes("session_id"), "{kind} runs {runs:?}");
            }
        }
    }

    #[test]
    fn operations_and_catalog_rows_are_in_bijection() {
        let schema = super::describe();
        let mut arms = Vec::new();
        for group in super::OPERATIONS {
            for arm in schema["$defs"][group]["oneOf"].as_array().unwrap() {
                let kind = arm["properties"]["kind"]["const"].as_str().unwrap();
                assert_eq!(arm["additionalProperties"], false, "{kind} accepts extras");
                // Only a shared read decodes in a `subscribe` frame.
                assert!(group == "Read" || arm["x-subscribable"] == false, "{kind}");
                arms.push(kind.to_owned());
            }
        }
        let mut rows: Vec<String> = super::catalog::CATALOG
            .iter()
            .map(|spec| spec.kind.to_owned())
            .collect();
        arms.sort();
        rows.sort();
        assert_eq!(arms, rows);
        rows.dedup();
        assert_eq!(arms, rows, "a kind is declared once");
    }

    #[test]
    fn current_operations_name_each_id_one_way() {
        // A path or a Wave name still stands for the Work these name.
        const NOT_YET_BY_ID: [(&str, &str); 15] = [
            // A definition is a file in a checkout.
            ("config.scope", "directory"),
            ("config.show", "directory"),
            ("flow.customize", "directory"),
            ("flow.ls", "directory"),
            ("flow.run", "directory"),
            ("flow.show", "directory"),
            ("memory.budget", "directory"),
            ("repo.ci", "wave"),
            ("repo.tracker", "directory"),
            // A selector a person types, not an ID.
            ("session.bind", "task"),
            ("skill.customize", "directory"),
            ("skill.ls", "directory"),
            ("skill.run", "directory"),
            ("skill.show", "directory"),
            // A `loopflow://` address resolves against a checkout.
            ("work.link.resolve", "directory"),
        ];
        let schema = super::describe();
        let mut paths = Vec::new();
        for group in super::OPERATIONS {
            for arm in schema["$defs"][group]["oneOf"].as_array().unwrap() {
                let kind = arm["properties"]["kind"]["const"].as_str().unwrap();
                // Local sync can start from a checkout before registration.
                for (name, field) in arm["properties"].as_object().unwrap() {
                    // A flag such as `run` names no Work or Run.
                    if field["type"] == "boolean" {
                        continue;
                    }
                    let banned = [
                        "work",
                        "session",
                        "run",
                        "steer",
                        "issue",
                        "task",
                        "wave",
                        "directory",
                    ];
                    if banned.contains(&name.as_str())
                        && !matches!(kind, "plan.sync" | "tracker.sync")
                    {
                        paths.push((kind.to_owned(), name.clone()));
                    }
                }
            }
        }
        paths.sort();
        let expected: Vec<(String, String)> = NOT_YET_BY_ID
            .iter()
            .map(|(kind, name)| ((*kind).to_owned(), (*name).to_owned()))
            .collect();
        assert_eq!(paths, expected);
    }

    #[test]
    fn terminal_close_schema_describes_every_reason_and_requires_one() {
        let schema = describe();
        assert_eq!(schema["x-terminal-close"]["tag"], 7);
        let validator = validator(&schema, &schema["x-terminal-close"]["payload"]);
        for reason in ["replaced", "finished", "retired"] {
            let close = serde_json::json!({"reason":reason});
            assert!(validator.is_valid(&close));
            let decoded: loopflow_execution::transport::wire::Close =
                serde_json::from_value(close.clone()).unwrap();
            assert_eq!(serde_json::to_value(decoded).unwrap(), close);
        }
        assert!(!validator.is_valid(&serde_json::json!({})));
        assert!(!validator.is_valid(&serde_json::json!({"reason":"unknown"})));
    }

    #[test]
    fn the_checked_in_schema_is_what_describe_prints() {
        let path = fixtures_root().join("server_schema.json");
        let saved = std::fs::read_to_string(&path).unwrap_or_default();
        let current = serde_json::to_string_pretty(&describe()).unwrap() + "\n";
        assert!(
            saved == current,
            "{} is stale; regenerate it from the repository root:\n  {REGENERATE}",
            path.display()
        );
    }
}
