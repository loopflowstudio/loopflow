//! Partial-to-strict `data-lf` Machine `Operation` expansion and validation.

use std::collections::HashMap;
use std::path::Path;
use std::sync::LazyLock;

use anyhow::{bail, Context, Result};
use loopflow_model::contract::SteerTarget;
use loopflow_model::id::WorkId;
use serde_json::Value;

use crate::lf::commands::memory::Target as MemoryTarget;
use crate::lf::commands::write::Write;
use crate::server::page_grant::{declared, in_repository, CREATION_ID_SENTINEL};
use crate::server::schema;
use crate::server::wire::Operation;

use super::html::{escape_single_quoted_attr, tags, unescape_html_attr, Source};

static OPERATION_SCHEMAS: LazyLock<HashMap<String, Value>> = LazyLock::new(operation_schemas);

/// What the build checkout supplies to an authored operation.
pub(super) struct Checkout<'a> {
    pub(super) root: &'a Path,
    /// The repository's Work: the parent of top-level Work and the scope of
    /// Work operations. `None` before this Machine plans the repository.
    pub(super) repository: Option<WorkId>,
    pub(super) steer: Option<&'a SteerTarget>,
}

/// Expand every `data-lf='…'` attribute in `input` into complete, strict wire
/// `Operation` JSON validated against `crate::server::wire::Operation`.
pub(super) fn expand(checkout: &Checkout<'_>, body: &str) -> Result<(String, Vec<Value>)> {
    let source = Source::authored(body);
    let mut out = String::with_capacity(body.len());
    let mut operations = Vec::new();
    let mut cursor = 0;
    for tag in tags(&source).filter(|tag| !tag.closing) {
        let Some((range, raw)) = tag.attribute("data-lf") else {
            continue;
        };
        let operation = compile_operation(
            checkout,
            &unescape_html_attr(raw),
            tag.site.name,
            tag.site.line,
        )?;
        let strict_json = serde_json::to_string(&operation).context("serialize Operation JSON")?;
        out.push_str(&body[cursor..range.start]);
        out.push_str("data-lf='");
        out.push_str(&escape_single_quoted_attr(&strict_json));
        out.push('\'');
        cursor = range.end;
        if let Some(value) = declared(checkout.steer, &operation) {
            if in_repository(checkout.repository.as_ref(), &value) {
                operations.push(value);
            }
        }
    }
    out.push_str(&body[cursor..]);
    Ok((out, operations))
}

fn operation_schemas() -> HashMap<String, Value> {
    let doc = schema::describe();
    let mut ops = HashMap::new();
    for group in ["Write", "Read", "ServerOperation", "MeasuredOperation"] {
        if let Some(arms) = doc["$defs"][group]["oneOf"].as_array() {
            for arm in arms {
                if let Some(kind) = arm["properties"]["kind"]["const"].as_str() {
                    ops.insert(kind.to_owned(), arm.clone());
                }
            }
        }
    }
    ops
}

fn compile_operation(
    checkout: &Checkout<'_>,
    raw: &str,
    elem: &str,
    line: usize,
) -> Result<Operation> {
    let mut value: Value = serde_json::from_str(raw).map_err(|err| {
        anyhow::anyhow!("line {line}: <{elem} data-lf=…> is not valid JSON: {err}")
    })?;
    let Some(object) = value.as_object_mut() else {
        bail!("line {line}: <{elem} data-lf=…> must be a JSON object");
    };
    let Some(kind) = object
        .get("kind")
        .and_then(Value::as_str)
        .map(str::to_owned)
    else {
        bail!("line {line}: <{elem} data-lf=…> requires a string `kind` field");
    };
    let Some(arm) = OPERATION_SCHEMAS.get(&kind) else {
        bail!("line {line}: <{elem} data-lf=…> unknown operation kind `{kind}`");
    };

    // Expand missing required properties from the operation's generated JSON Schema.
    let properties = arm.get("properties").and_then(Value::as_object);
    let required: Vec<&str> = arm
        .get("required")
        .and_then(Value::as_array)
        .map(|items| items.iter().filter_map(Value::as_str).collect())
        .unwrap_or_default();

    if let Some(props) = properties {
        let unknown: Vec<&str> = object
            .keys()
            .filter(|key| !props.contains_key(*key))
            .map(String::as_str)
            .collect();
        if !unknown.is_empty() {
            bail!(
                "line {line}: <{elem} data-lf=…> `{kind}` has no field {}",
                quoted_list(&unknown)
            );
        }
    }

    // Authors may name Work as people do; the wire takes its ID.
    for field in ["work_id", "parent_id"] {
        let Some(named) = object.get(field).and_then(Value::as_str) else {
            continue;
        };
        if WorkId::parse(named).is_ok() {
            continue;
        }
        let work = crate::lf::commands::work::lookup(checkout.root, named)?.with_context(|| {
            format!("line {line}: <{elem} data-lf=…> `{named}` names no Work here")
        })?;
        object.insert(field.to_owned(), serde_json::to_value(work.id)?);
    }

    for &field in &required {
        if object.contains_key(field) {
            continue;
        }
        if field == "creation_id" {
            object.insert(
                field.to_owned(),
                Value::String(CREATION_ID_SENTINEL.to_owned()),
            );
            continue;
        }
        if field == "parent_id" || (field == "repository" && kind.starts_with("memory.")) {
            if let Some(repository) = &checkout.repository {
                object.insert(field.to_owned(), serde_json::to_value(repository)?);
            }
            continue;
        }
        if field == "target" && kind == "memory.add" {
            object.insert(
                field.to_owned(),
                serde_json::to_value(MemoryTarget::Ambient)?,
            );
            continue;
        }
        if field == "target" && kind == "steer.send" {
            if let Some(steer) = checkout.steer {
                object.insert(field.to_owned(), serde_json::to_value(steer)?);
            }
            continue;
        }
        if let Some(default_value) = properties
            .and_then(|props| props.get(field))
            .and_then(default_for_schema)
        {
            object.insert(field.to_owned(), default_value);
        }
    }
    let missing: Vec<&str> = required
        .iter()
        .copied()
        .filter(|field| !object.contains_key(*field))
        .collect();
    if !missing.is_empty() {
        bail!(
            "line {line}: <{elem} data-lf=…> `{kind}` requires {}",
            quoted_list(&missing)
        );
    }

    if kind.starts_with("memory.") && !in_repository(checkout.repository.as_ref(), &value) {
        bail!("line {line}: <{elem} data-lf=…> `{kind}` requires the page's registered repository");
    }

    // Strict wire validation via deserializing `Operation` (enforces `deny_unknown_fields`).
    let mut operation = serde_json::from_value(value).map_err(|err| {
        anyhow::anyhow!("line {line}: <{elem} data-lf=…> invalid `{kind}` operation: {err}")
    })?;

    // Freeze additions to the page's Work. An ambient promotion stays relative.
    if let Operation::Write(Write::MemoryAdd {
        repository,
        target: target @ MemoryTarget::Ambient,
        ..
    }) = &mut operation
    {
        *target = match checkout.steer {
            Some(SteerTarget::Work { work_id }) if work_id.as_str() != repository.as_str() => {
                MemoryTarget::Task(work_id.to_string())
            }
            Some(SteerTarget::Work { .. } | SteerTarget::Session { .. }) => MemoryTarget::Repository,
            _ => bail!(
                "line {line}: <{elem} data-lf=…> `{kind}` requires `target` because the page's Work is unregistered"
            ),
        };
    }
    Ok(operation)
}

fn quoted_list(fields: &[&str]) -> String {
    fields
        .iter()
        .map(|field| format!("`{field}`"))
        .collect::<Vec<_>>()
        .join(", ")
}

fn default_for_schema(schema: &Value) -> Option<Value> {
    if schema_allows_null(schema) {
        return Some(Value::Null);
    }
    match schema.get("type").and_then(Value::as_str) {
        Some("boolean") => Some(Value::Bool(false)),
        Some("array") => Some(Value::Array(Vec::new())),
        _ => None,
    }
}

fn schema_allows_null(schema: &Value) -> bool {
    if let Some(ty) = schema.get("type") {
        if ty.as_str() == Some("null")
            || ty
                .as_array()
                .is_some_and(|arr| arr.iter().any(|v| v.as_str() == Some("null")))
        {
            return true;
        }
    }
    ["anyOf", "oneOf"].iter().any(|key| {
        schema
            .get(*key)
            .and_then(Value::as_array)
            .is_some_and(|variants| variants.iter().any(schema_allows_null))
    })
}

#[cfg(test)]
mod tests {
    use super::{compile_operation, Checkout, CREATION_ID_SENTINEL};
    use loopflow_model::id::WorkId;
    use std::path::Path;

    #[test]
    fn additions_freeze_the_page_owner_but_promotions_keep_ambient() {
        use loopflow_model::contract::SteerTarget;
        use serde_json::json;

        let repo = WorkId::parse("repo_33333333333333333333333333333333").unwrap();
        let task = WorkId::parse("task_11111111111111111111111111111111").unwrap();
        let wave = WorkId::parse("22222222-2222-4222-8222-222222222222").unwrap();
        for (steer, target) in [
            (
                SteerTarget::Work {
                    work_id: task.clone(),
                },
                json!({"kind":"task","id":task}),
            ),
            (
                SteerTarget::Work {
                    work_id: wave.clone(),
                },
                json!({"kind":"task","id":wave}),
            ),
            (
                SteerTarget::Work {
                    work_id: repo.clone(),
                },
                json!({"kind":"repository"}),
            ),
            (
                SteerTarget::Session {
                    session_id: "session_test".into(),
                },
                json!({"kind":"repository"}),
            ),
        ] {
            let checkout = Checkout {
                root: Path::new("/other/machine"),
                repository: Some(repo.clone()),
                steer: Some(&steer),
            };
            let (_, actions) = super::expand(&checkout, r#"
                <button data-lf='{"kind":"memory.add","body":"Note"}'></button>
                <button data-lf='{"kind":"memory.add","target":{"kind":"ambient"},"body":"Note"}'></button>
                <button data-lf='{"kind":"memory.add","target":{"kind":"ambient","id":null},"body":"Note"}'></button>
                <button data-lf='{"kind":"memory.promote","id":"mem_1","target":{"kind":"ambient"}}'></button>
            "#).unwrap();
            assert_eq!(
                actions[0],
                json!({"kind":"memory.add","body":"Note","repository":repo,"target":target})
            );
            assert_eq!(actions[1], actions[0]);
            assert_eq!(actions[2], actions[0]);
            assert_eq!(actions[3]["target"], json!({"kind":"ambient"}));
            assert!(compile_operation(
                &checkout,
                r#"{"kind":"memory.promote","id":"mem_1"}"#,
                "button",
                1
            )
            .unwrap_err()
            .to_string()
            .contains("requires `target`"));
        }
    }

    #[test]
    fn memory_cannot_supply_a_missing_or_foreign_registration() {
        let mut checkout = Checkout {
            root: Path::new("/other/machine"),
            repository: None,
            steer: None,
        };
        let add = r#"{"kind":"memory.add","body":"Note","target":{"kind":"ambient"}}"#;
        let error = compile_operation(&checkout, add, "button", 1).unwrap_err();
        assert!(
            error.to_string().contains("requires `repository`"),
            "{error}"
        );
        checkout.repository = Some(WorkId::parse("repo_33333333333333333333333333333333").unwrap());
        let error = compile_operation(&checkout, add, "button", 1).unwrap_err();
        assert!(error.to_string().contains("requires `target`"), "{error}");
        let foreign = r#"{"kind":"memory.retire","repository":"repo_44444444444444444444444444444444","id":"mem_1"}"#;
        assert!(compile_operation(&checkout, foreign, "button", 1).is_err());
    }

    #[test]
    fn data_lf_expands_partial_work_create_into_strict_operation_and_rejects_unknown_fields() {
        let repository = WorkId::parse("repo_33333333333333333333333333333333").unwrap();
        let checkout = Checkout {
            root: Path::new("/tmp/repo"),
            repository: Some(repository.clone()),
            steer: None,
        };
        let strict = compile_operation(
            &checkout,
            r#"{"kind":"work.create","title":"Prune retry log rows"}"#,
            "button",
            12,
        )
        .unwrap();
        let parsed: serde_json::Value = serde_json::to_value(&strict).unwrap();
        assert_eq!(parsed["kind"], "work.create");
        assert_eq!(parsed["parent_id"], repository.as_str());
        assert_eq!(parsed["creation_id"], CREATION_ID_SENTINEL);
        assert_eq!(parsed["title"], "Prune retry log rows");
        assert_eq!(parsed["run"], false);
        assert!(parsed["flow"].is_null());

        let unknown_field = compile_operation(
            &checkout,
            r#"{"kind":"work.create","title":"Ok","bogus":1}"#,
            "button",
            14,
        )
        .unwrap_err()
        .to_string();
        assert!(unknown_field.contains("line 14"), "{unknown_field}");
        assert!(unknown_field.contains("<button"), "{unknown_field}");
        assert!(
            unknown_field.contains("no field `bogus`"),
            "{unknown_field}"
        );

        let misspelled = compile_operation(
            &checkout,
            r#"{"kind":"work.create","titel":"Ok"}"#,
            "button",
            15,
        )
        .unwrap_err()
        .to_string();
        assert!(misspelled.contains("no field `titel`"), "{misspelled}");

        let unknown_kind = compile_operation(&checkout, r#"{"kind":"task.fly"}"#, "button", 19)
            .unwrap_err()
            .to_string();
        assert!(unknown_kind.contains("line 19"), "{unknown_kind}");
        assert!(unknown_kind.contains("task.fly"), "{unknown_kind}");
    }
}
