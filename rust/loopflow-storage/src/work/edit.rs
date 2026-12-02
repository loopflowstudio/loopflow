//! Shared Work values. Execution, Workflow positions, paths and controls are absent.
use crate::{StoreError, StoreResult};
use loopflow_model::plan::WorkValue;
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

    pub fn canonicalized(&self) -> StoreResult<Self> {
        let mut edit = self.clone();
        let table = crate::sqlite::planning_write::table(&edit.change);
        edit.target = match table {
            "waves" | "task_comments" => loopflow_model::id::canonical_uuid(&edit.target),
            "projects" => loopflow_model::id::canonical_prefixed(&edit.target, "proj_"),
            "tasks" => loopflow_model::id::canonical_prefixed(&edit.target, "task_"),
            "work_memories" => loopflow_model::durable::MemoryId::parse(&edit.target)
                .map_err(|error| StoreError::InvalidData(error.to_string()))?
                .to_string(),
            _ => unreachable!("Work tables are exhaustive"),
        };
        edit.change
            .canonicalize()
            .map_err(|error| StoreError::InvalidData(error.to_string()))?;
        Ok(edit)
    }

    pub fn key(&self) -> (&str, &str) {
        (&self.target, self.change.field())
    }
}

fn known_fields<'de, D, T>(deserializer: D) -> Result<Vec<T>, D::Error>
where
    D: serde::Deserializer<'de>,
    T: serde::de::DeserializeOwned,
{
    Vec::<Value>::deserialize(deserializer)?
        .into_iter()
        .filter(|entry| {
            if let Some(name) = entry["field"].as_str() {
                if !WorkValue::knows_field(name) {
                    tracing::warn!(field = name, "skipped an unknown plan field");
                    return false;
                }
            }
            true
        })
        .map(|entry| serde_json::from_value(entry).map_err(serde::de::Error::custom))
        .collect()
}

/// Read a saved tracker baseline using the same fields as a plan record.
pub fn known_values(values: Value) -> StoreResult<Vec<WorkValue>> {
    Ok(known_fields(values)?)
}

pub(crate) fn validate(value: &WorkValue) -> StoreResult<()> {
    match value {
        WorkValue::WaveName(name) => return validate_wave_name(name),
        WorkValue::MemoryText(text) if text.trim().is_empty() => {
            return Err(StoreError::InvalidData("memory body is empty".into()))
        }
        WorkValue::Disposition(v) if !matches!(v.planning_completed, 0 | 1) => {
            return Err(StoreError::InvalidData("invalid completion value".into()))
        }
        _ => {}
    }
    Ok(())
}

pub(crate) fn validate_wave_name(name: &str) -> StoreResult<()> {
    if name.is_empty() || name.contains(['/', '\\']) || matches!(name, "." | "..") {
        return Err(StoreError::InvalidData(format!(
            "Wave name must be one segment: {name:?}"
        )));
    }
    Ok(())
}
