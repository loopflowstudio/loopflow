//! Shared Work values. Execution, Workflow positions, paths and controls are absent.
use crate::{StoreError, StoreResult};
use loopflow_model::{id::work_path_segments, plan::WorkValue};
use serde::{Deserialize, Serialize};
use serde_json::Value;

/// An edit carries its target; its value determines the scope and conflict field.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct WorkEdit {
    pub target: String,
    pub change: WorkValue,
}

impl WorkEdit {
    pub fn for_target(target: &str, values: &[WorkValue]) -> Vec<Self> {
        values
            .iter()
            .cloned()
            .map(|change| Self {
                target: target.into(),
                change,
            })
            .collect()
    }
}

/// Read a saved tracker baseline, skipping fields added by later builds.
pub fn known_values(values: Value) -> StoreResult<Vec<WorkValue>> {
    let mut known = Vec::new();
    for entry in Vec::<Value>::deserialize(values)? {
        if let Some(name) = entry["field"].as_str() {
            if !WorkValue::knows_field(name) {
                tracing::warn!(field = name, "skipped an unknown plan field");
                continue;
            }
        }
        known.push(serde_json::from_value(entry)?);
    }
    Ok(known)
}

pub(crate) fn validate(value: &WorkValue) -> StoreResult<()> {
    match value {
        WorkValue::WaveName(name) => return validate_work_name(name),
        WorkValue::MemoryText(text) if text.trim().is_empty() => {
            return Err(StoreError::InvalidData("memory body is empty".into()))
        }
        WorkValue::Disposition(v) if !matches!(v.planning_completed, 0 | 1) => {
            return Err(StoreError::InvalidData("invalid completion value".into()))
        }
        WorkValue::TaskPullRequest(pr)
            if pr.number == 0
                || (pr.merged_at.is_some()
                    && pr.phase != loopflow_model::plan::PublishedPrPhase::Merged)
                || !(pr.url.starts_with("https://") || pr.url.starts_with("http://"))
                || pr.url.chars().any(char::is_whitespace)
                || pr.url.chars().any(char::is_control) =>
        {
            return Err(StoreError::InvalidData(
                "invalid published pull request".into(),
            ))
        }
        _ => {}
    }
    Ok(())
}

pub fn validate_work_name(name: &str) -> StoreResult<()> {
    if name.trim().is_empty() {
        return Err(StoreError::InvalidData("Work name cannot be empty".into()));
    }
    if name.contains(['/', '\\', '\0']) || matches!(name, "." | "..") {
        let mut error = format!("Work name must be one segment: {name:?}");
        if let Some((parent, name)) = work_path_segments(name).and_then(|_| name.rsplit_once('/')) {
            error.push_str(&format!(". Use --name {name} --parent {parent}"));
        }
        return Err(StoreError::InvalidData(error));
    }
    Ok(())
}
