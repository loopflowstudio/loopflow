//! Shared Work values. Execution, Workflow positions, paths and controls are absent.
use crate::{StoreError, StoreResult};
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
            "task_issue_links" => loopflow_model::id::canonical_prefixed(&edit.target, "task_"),
            "work_memories" => loopflow_model::durable::MemoryId::parse(&edit.target)
                .map_err(|error| StoreError::InvalidData(error.to_string()))?
                .to_string(),
            _ => unreachable!("Work tables are exhaustive"),
        };
        edit.change.canonicalize()?;
        Ok(edit)
    }

    pub fn key(&self) -> (&str, &str) {
        (&self.target, self.change.field())
    }
}

/// One field of a record, with when and where its value was written. The
/// newest stamp is the field's value on every Machine: `at` first, then the
/// Machine's id.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct StampedValue {
    #[serde(flatten)]
    pub value: WorkValue,
    /// Milliseconds, never behind a stamp its writer had seen.
    pub at: i64,
    pub machine: String,
}

/// A Wave, Project, Task or comment as it travels between Machines: every
/// field it has, each with its stamp. A hub exchange and a plan ref carry
/// exactly this. A field this build does not know, from a Machine on another
/// build, is skipped and logged; the rest of the record still reads.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct StampedRecord {
    /// `waves`, `projects`, `tasks` or `task_comments`.
    pub table: String,
    pub id: String,
    #[serde(deserialize_with = "known_fields")]
    pub fields: Vec<StampedValue>,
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

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Disposition {
    pub planning_state: Option<String>,
    pub planning_completed: i64,
    pub planning_completed_at: Option<String>,
}
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CommentContent {
    pub body: String,
    pub author: loopflow_model::comment::TaskCommentAuthor,
    pub created_at: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MemoryText {
    pub title: Option<String>,
    pub body: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TaskIssueLink {
    pub tracker: String,
    pub issue_id: String,
}

macro_rules! work_values {
    ($(($variant:ident, $field:literal, $value:ty)),* $(,)?) => {
        #[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
        #[serde(tag = "field", content = "value")]
        pub enum WorkValue {
            $(#[serde(rename = $field)] $variant($value),)*
        }
        impl WorkValue {
            fn knows_field(name: &str) -> bool {
                matches!(name, $($field)|*)
            }

            /// The typed variant is also its portable conflict key.
            pub fn field(&self) -> &'static str {
                match self { $(Self::$variant(_) => $field,)* }
            }
            pub fn value(&self) -> StoreResult<Value> {
                Ok(match self { $(Self::$variant(v) => serde_json::to_value(v)?,)* })
            }

        }
    }
}
work_values! {
    (WaveName, "wave_name", String),
    (WaveParent, "wave_parent", Option<String>),
    // Captured only once a Wave is removed, so live Waves exchange as before.
    (WaveRetired, "wave_retired", Option<i64>),
    (WaveRetiredInto, "wave_retired_into", Option<String>),
    (TaskIssueLink, "task_issue_link", TaskIssueLink),
    (MemoryOwner, "memory_owner", loopflow_model::durable::MemoryOwner),
    (MemoryText, "memory_text", MemoryText),
    (MemoryRetiredAt, "memory_retired_at", Option<i64>),
    (MemorySource, "memory_source", String),
    (MemoryCreatedAt, "memory_created_at", i64),
    (ProjectWave, "project_wave", String),
    (ProjectLinearId, "project_linear_id", Option<String>),
    (ProjectSlug, "project_slug", Option<String>),
    (ProjectName, "project_name", Option<String>),
    (ProjectSummary, "project_summary", String),
    (ProjectDescription, "project_description", Option<String>),
    (ProjectStatus, "project_status", crate::work::project::ProjectStatus),
    (ProjectRank, "project_rank", u32),
    (ProjectInitiatives, "project_initiatives", Vec<String>),
    (ProjectTeams, "project_teams", Vec<String>),
    (TaskProject, "task_project", Option<String>),
    // The Task this one was filed from.
    (TaskParent, "task_parent", Option<String>),
    (TaskLinearId, "task_linear_id", Option<String>),
    (TaskIdentifier, "task_identifier", String),
    (TaskTitle, "task_title", Option<String>),
    (TaskDescription, "task_description", Option<String>),
    (TaskRank, "task_rank", u32),
    (TaskAssignee, "task_assignee", Option<String>),
    (TaskDueDate, "task_due_date", Option<String>),
    (TaskDeletedAt, "task_deleted_at", Option<i64>),
    (TaskUrl, "task_url", Option<String>),
    (TaskBranch, "task_branch", Option<String>),
    (TaskTeam, "task_team", Option<String>),
    (CommentTask, "comment_task", String),
    (Disposition, "disposition", Disposition),
    (CommentContent, "comment_content", CommentContent),
}

impl WorkValue {
    fn canonicalize(&mut self) -> StoreResult<()> {
        use loopflow_model::id::{canonical_prefixed, canonical_task_identifier, canonical_uuid};
        match self {
            Self::WaveParent(v)
            | Self::WaveRetiredInto(v)
            | Self::ProjectLinearId(v)
            | Self::TaskLinearId(v)
            | Self::TaskAssignee(v)
            | Self::TaskTeam(v) => {
                if let Some(v) = v {
                    *v = canonical_uuid(v);
                }
            }
            Self::TaskProject(Some(v)) => *v = canonical_prefixed(v, "proj_"),
            Self::ProjectWave(v) => *v = canonical_uuid(v),
            Self::CommentTask(v) | Self::TaskParent(Some(v)) => *v = canonical_prefixed(v, "task_"),
            Self::TaskIdentifier(v) => *v = canonical_task_identifier(v),
            Self::ProjectInitiatives(values) | Self::ProjectTeams(values) => {
                let mut seen = std::collections::BTreeMap::new();
                for value in values {
                    let canonical = canonical_uuid(value);
                    if let Some(original) = seen.insert(canonical.clone(), value.clone()) {
                        if original != *value {
                            return Err(StoreError::InvalidData(format!(
                                "canonical identity collision: membership: {original} / {value}"
                            )));
                        }
                    }
                    *value = canonical;
                }
            }
            _ => {}
        }
        Ok(())
    }

    pub fn validate(&self) -> StoreResult<()> {
        match self {
            Self::MemoryText(text) if text.body.trim().is_empty() => {
                return Err(StoreError::InvalidData("memory body is empty".into()))
            }
            Self::Disposition(v) if !matches!(v.planning_completed, 0 | 1) => {
                return Err(StoreError::InvalidData("invalid completion value".into()))
            }
            _ => {}
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::{StampedRecord, WorkValue};

    #[test]
    fn malformed_known_fields_fail_the_record() {
        let record = serde_json::json!({"table":"waves","id":"w","fields":[
            {"field":"wave_name","value":false,"at":3,"machine":"home_a"}
        ]});
        assert!(serde_json::from_value::<StampedRecord>(record).is_err());
    }

    #[test]
    fn a_record_from_another_build_reads_without_the_fields_this_build_dropped() {
        let record: StampedRecord = serde_json::from_str(
            r#"{"table":"waves","id":"w","fields":[
                {"field":"wave_name","value":"billing","at":3,"machine":"home_a"},
                {"field":"wave_project","value":"proj_1","at":4,"machine":"home_a"}]}"#,
        )
        .unwrap();
        assert_eq!(record.fields.len(), 1);
        assert_eq!(
            record.fields[0].value,
            WorkValue::WaveName("billing".into())
        );
        assert_eq!(record.fields[0].at, 3);
    }
}
