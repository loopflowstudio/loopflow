//! Partial-to-strict `data-lf` Machine `Operation` expansion and validation.

use std::collections::HashMap;
use std::path::Path;
use std::sync::LazyLock;

use anyhow::{bail, Context, Result};
use serde_json::Value;

use crate::server::page_grant::{declared, REQUEST_ID_SENTINEL};
use crate::server::schema;
use crate::server::wire::Operation;

use super::html::{escape_single_quoted_attr, tags, unescape_html_attr, Source};

static OPERATION_SCHEMAS: LazyLock<HashMap<String, Value>> = LazyLock::new(operation_schemas);

/// Expand every `data-lf='…'` attribute in `input` into complete, strict wire
/// `Operation` JSON validated against `crate::server::wire::Operation`.
pub(super) fn expand(repo_root: &Path, body: &str) -> Result<(String, Vec<Value>)> {
    let source = Source::authored(body);
    let mut out = String::with_capacity(body.len());
    let mut operations = Vec::new();
    let mut cursor = 0;
    for tag in tags(&source).filter(|tag| !tag.closing) {
        let Some((range, raw)) = tag.attribute("data-lf") else {
            continue;
        };
        let operation = compile_operation(
            repo_root,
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
        if let Some(value) = declared(repo_root, &operation) {
            operations.push(value);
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

fn compile_operation(repo_root: &Path, raw: &str, elem: &str, line: usize) -> Result<Operation> {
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

    for &field in &required {
        if object.contains_key(field) {
            continue;
        }
        if field == "directory" {
            object.insert(
                field.to_owned(),
                Value::String(repo_root.to_string_lossy().into_owned()),
            );
            continue;
        }
        if field == "request_id" {
            object.insert(
                field.to_owned(),
                Value::String(REQUEST_ID_SENTINEL.to_owned()),
            );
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

    // Strict wire validation via deserializing `Operation` (enforces `deny_unknown_fields`).
    serde_json::from_value(value).map_err(|err| {
        anyhow::anyhow!("line {line}: <{elem} data-lf=…> invalid `{kind}` operation: {err}")
    })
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
    use super::{compile_operation, REQUEST_ID_SENTINEL};
    use std::path::Path;

    #[test]
    fn data_lf_expands_partial_task_create_into_strict_operation_and_rejects_unknown_fields() {
        let strict = compile_operation(
            Path::new("/tmp/repo"),
            r#"{"kind":"task.create","title":"Prune retry log rows"}"#,
            "button",
            12,
        )
        .unwrap();
        let parsed: serde_json::Value = serde_json::to_value(&strict).unwrap();
        assert_eq!(parsed["kind"], "task.create");
        assert_eq!(parsed["directory"], "/tmp/repo");
        assert_eq!(parsed["request_id"], REQUEST_ID_SENTINEL);
        assert_eq!(parsed["title"], "Prune retry log rows");
        assert_eq!(parsed["run"], false);
        assert!(parsed["wave"].is_null());

        let unknown_field = compile_operation(
            Path::new("/tmp/repo"),
            r#"{"kind":"task.create","title":"Ok","bogus":1}"#,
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
            Path::new("/tmp/repo"),
            r#"{"kind":"task.create","titel":"Ok"}"#,
            "button",
            15,
        )
        .unwrap_err()
        .to_string();
        assert!(misspelled.contains("no field `titel`"), "{misspelled}");

        let unknown_kind = compile_operation(
            Path::new("/tmp/repo"),
            r#"{"kind":"task.fly"}"#,
            "button",
            19,
        )
        .unwrap_err()
        .to_string();
        assert!(unknown_kind.contains("line 19"), "{unknown_kind}");
        assert!(unknown_kind.contains("task.fly"), "{unknown_kind}");
    }
}
