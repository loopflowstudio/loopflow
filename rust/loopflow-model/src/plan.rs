//! Planning values and the versioned protocol between a Machine and its hub.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::durable::{DurableDataError, MachineId, MemoryId, RepositoryId};
use crate::id::WorkId;

pub use crate::contract::SyncScope;

pub const PLAN_PROTOCOL_VERSION: u32 = 6;

impl SyncScope {
    pub fn personal_root() -> Self {
        Self::PersonalRoot {
            work_id: WorkId::personal_root(),
        }
    }

    pub fn repository(repository_id: RepositoryId) -> Self {
        Self::Repository {
            work_id: WorkId::parse(repository_id.as_str()).expect("repository plans have Work IDs"),
        }
    }

    pub fn repository_id(&self) -> Option<RepositoryId> {
        match self {
            Self::Repository { work_id } => work_id.to_repository_id(),
            Self::PersonalRoot { .. } => None,
        }
    }

    pub fn channel_id(&self) -> &str {
        match self {
            Self::Repository { work_id } | Self::PersonalRoot { work_id } => work_id.as_str(),
        }
    }
}

pub fn valid_setting_key(key: &str) -> bool {
    !key.split('.').any(str::is_empty) && !key.chars().any(char::is_control)
}

/// The Hub and local Work writer both enforce the Machine boundary, even
/// when a declaration did not go through the CLI catalogue.
pub fn host_local_setting(key: &str) -> bool {
    let parts: Vec<_> = key.split('.').collect();
    let mut path = parts.as_slice();
    loop {
        path = match path {
            ["skill" | "skills" | "wave" | "waves", _, rest @ ..] => rest,
            ["graphs", _, "steps", _, rest @ ..] => rest,
            _ => break,
        };
    }
    matches!(
        path,
        [
            "chrome"
                | "paste"
                | "hub"
                | "repo_root"
                | "workspaces_dir"
                | "repositories"
                | "portfolio"
                | "stream",
            ..
        ] | [
            "pools"
                | "forward"
                | "ondemands"
                | "connections"
                | "approvers"
                | "scratch"
                | "session"
                | "history"
                | "logs",
            ..
        ] | ["context", "paste", ..]
            | ["machine", "jobs" | "public", ..]
    )
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct PlanApplyRequest {
    pub protocol_version: u32,
    pub scope: SyncScope,
    pub sender_machine: MachineId,
    /// The sender's sequence for this page. A retry keeps the same sequence and records.
    pub sender_seq: i64,
    pub records: Vec<PlanRecord>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct PlanApplyResponse {
    pub protocol_version: u32,
    pub not_taken: Vec<NotTakenRecord>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct PlanChangesRequest {
    pub protocol_version: u32,
    pub scope: SyncScope,
    /// The last hub sequence applied here. Null starts at the beginning.
    #[serde(deserialize_with = "Option::deserialize")]
    pub since: Option<i64>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct PlanChangesResponse {
    pub protocol_version: u32,
    pub records: Vec<PlanRecord>,
    pub seq: i64,
    pub more: bool,
}

/// A record the hub orders as a set of changed fields.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct PlanRecord {
    pub kind: PlanRecordKind,
    pub id: String,
    pub fields: Vec<PlanField>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum PlanRecordKind {
    Work,
    WorkLink,
    WorkSetting,
    WorkMemory,
    Comment,
    UsageDailyRollup,
    UsageHourlyRollup,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorkLinkId(String);

impl WorkLinkId {
    pub fn parse(value: &str) -> Result<Self, DurableDataError> {
        let invalid = || DurableDataError::InvalidId("expected a Work link ID".into());
        let suffix = value.strip_prefix("link_").ok_or_else(invalid)?;
        WorkId::parse(suffix.strip_suffix("_initiative").unwrap_or(suffix))
            .map_err(|_| invalid())?;
        Ok(Self(value.to_owned()))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommentId(String);

impl CommentId {
    pub fn parse(value: &str) -> Result<Self, DurableDataError> {
        // Asana's tracker adapter saves the story GID directly.
        if !value.is_empty() && value.bytes().all(|byte| byte.is_ascii_digit()) {
            return Ok(Self(value.to_owned()));
        }
        let canonical = value.to_ascii_lowercase();
        uuid::Uuid::parse_str(&canonical).map_err(|_| {
            DurableDataError::InvalidId("expected a UUID or Asana story GID".into())
        })?;
        Ok(Self(canonical))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum RollupBucket {
    Day(String),
    Hour(String),
}

impl From<String> for RollupBucket {
    fn from(value: String) -> Self {
        if value.contains('T') {
            Self::Hour(value)
        } else {
            Self::Day(value)
        }
    }
}

impl RollupBucket {
    fn kind(&self) -> PlanRecordKind {
        match self {
            Self::Day(_) => PlanRecordKind::UsageDailyRollup,
            Self::Hour(_) => PlanRecordKind::UsageHourlyRollup,
        }
    }

    pub fn as_str(&self) -> &str {
        match self {
            Self::Day(value) | Self::Hour(value) => value,
        }
    }

    fn valid(&self) -> bool {
        let day = match self {
            Self::Day(day) => day.as_str(),
            Self::Hour(hour) => {
                let Some((day, clock)) = hour.split_once('T') else {
                    return false;
                };
                let Some(h) = clock.strip_suffix(":00:00Z") else {
                    return false;
                };
                if h.len() != 2 || !h.bytes().all(|b| b.is_ascii_digit()) || h > "23" {
                    return false;
                }
                day
            }
        };
        day.len() == 10
            && day.as_bytes()[4] == b'-'
            && day.as_bytes()[7] == b'-'
            && time::Date::parse(day, &time::format_description::well_known::Iso8601::DATE).is_ok()
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct RollupKey {
    pub machine: MachineId,
    pub bucket: RollupBucket,
    pub work: String,
    pub skill: String,
    pub agent: String,
}

impl RollupKey {
    pub fn parts(&self) -> [&str; 5] {
        [
            self.machine.as_str(),
            self.bucket.as_str(),
            &self.work,
            &self.skill,
            &self.agent,
        ]
    }

    pub fn record_id(&self) -> Result<String, serde_json::Error> {
        serde_json::to_string(&self.parts())
    }

    pub fn parse(id: &str) -> Result<Self, DurableDataError> {
        let invalid = || DurableDataError::InvalidId("invalid usage rollup ID".into());
        let [machine, date, work, skill, agent]: [String; 5] =
            serde_json::from_str(id).map_err(|_| invalid())?;
        let machine = MachineId::parse(&machine)?;
        let key = Self {
            machine,
            bucket: date.into(),
            work,
            skill,
            agent,
        };
        key.validate()?;
        if key.record_id().map_err(|_| invalid())? != id {
            return Err(invalid());
        }
        Ok(key)
    }

    pub fn validate(&self) -> Result<(), DurableDataError> {
        if !self.bucket.valid()
            || (!self.work.is_empty()
                && !WorkId::parse(&self.work).is_ok_and(|id| id.as_str() == self.work))
            || !portable_usage_dimension(&self.skill)
            || !portable_usage_dimension(&self.agent)
        {
            return Err(DurableDataError::InvalidId(
                "invalid usage rollup dimensions".into(),
            ));
        }
        Ok(())
    }
}

// Skill/model names may be namespaced, but never carry a local path or URL.
pub fn portable_usage_dimension(value: &str) -> bool {
    !value.split(':').any(|part| part.starts_with(['/', '~']))
        && !value.split('/').any(|part| matches!(part, "." | ".."))
        && !value.chars().any(|c| c.is_control() || matches!(c, '\\'))
}

#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum PlanRecordId {
    Work(WorkId),
    WorkLink(WorkLinkId),
    WorkSetting(String),
    WorkMemory(MemoryId),
    Comment(CommentId),
    UsageRollup { id: String, key: RollupKey },
}

impl PlanRecordId {
    pub fn parse(kind: PlanRecordKind, value: &str) -> Result<Self, DurableDataError> {
        match kind {
            PlanRecordKind::Work => WorkId::parse(value)
                .map(Self::Work)
                .map_err(|error| DurableDataError::InvalidId(error.to_string())),
            PlanRecordKind::WorkLink => WorkLinkId::parse(value).map(Self::WorkLink),
            PlanRecordKind::WorkSetting => {
                let invalid = || DurableDataError::InvalidId("invalid Work setting ID".into());
                let (owner, key) = value.split_once(':').ok_or_else(invalid)?;
                let owner = WorkId::parse(owner).map_err(|_| invalid())?;
                if !valid_setting_key(key) {
                    return Err(invalid());
                }
                Ok(Self::WorkSetting(format!("{owner}:{key}")))
            }
            PlanRecordKind::WorkMemory => MemoryId::parse(value).map(Self::WorkMemory),
            PlanRecordKind::Comment => CommentId::parse(value).map(Self::Comment),
            PlanRecordKind::UsageDailyRollup | PlanRecordKind::UsageHourlyRollup => {
                let key = RollupKey::parse(value)?;
                if key.bucket.kind() != kind {
                    return Err(DurableDataError::InvalidId(
                        "wrong usage bucket for record kind".into(),
                    ));
                }
                Ok(Self::UsageRollup {
                    id: value.to_owned(),
                    key,
                })
            }
        }
    }

    pub fn as_str(&self) -> &str {
        match self {
            Self::Work(id) => id.as_str(),
            Self::WorkLink(id) => id.as_str(),
            Self::WorkMemory(id) => id.as_str(),
            Self::Comment(id) => id.as_str(),
            Self::WorkSetting(id) | Self::UsageRollup { id, .. } => id,
        }
    }

    pub fn kind(&self) -> PlanRecordKind {
        match self {
            Self::Work(_) => PlanRecordKind::Work,
            Self::WorkLink(_) => PlanRecordKind::WorkLink,
            Self::WorkMemory(_) => PlanRecordKind::WorkMemory,
            Self::Comment(_) => PlanRecordKind::Comment,
            Self::WorkSetting(_) => PlanRecordKind::WorkSetting,
            Self::UsageRollup { key, .. } => key.bucket.kind(),
        }
    }
}

/// An incoming record whose ID and field keys have been checked against its kind.
#[derive(Debug)]
pub struct DecodedPlanRecord<'a> {
    id: PlanRecordId,
    wire: &'a PlanRecord,
}

impl DecodedPlanRecord<'_> {
    pub fn id(&self) -> &PlanRecordId {
        &self.id
    }

    /// Keep the sender's spelling in receipts so it can identify the refused record.
    pub fn wire_id(&self) -> &str {
        &self.wire.id
    }

    pub fn fields(&self) -> &[PlanField] {
        &self.wire.fields
    }
}

impl PlanRecord {
    pub fn decode(&self) -> Result<DecodedPlanRecord<'_>, DurableDataError> {
        let invalid = |reason: &str| {
            DurableDataError::InvalidPlanRecord(format!("{:?} {} {reason}", self.kind, self.id))
        };
        let id = PlanRecordId::parse(self.kind, &self.id)
            .map_err(|_| invalid("has an invalid ID for its kind"))?;
        if self.fields.is_empty() {
            return Err(invalid("has no fields"));
        }
        let mut names = std::collections::BTreeSet::new();
        for field in &self.fields {
            if field.kind() != self.kind {
                return Err(invalid("carries a field of another kind"));
            }
            if !names.insert(field.field()) {
                return Err(invalid("repeats a field"));
            }
        }
        Ok(DecodedPlanRecord { id, wire: self })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct NotTakenRecord {
    pub kind: PlanRecordKind,
    pub id: String,
    pub reason: String,
}

/// Shared Project status, independent of a provider’s display label.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum ProjectStatus {
    Backlog,
    Planned,
    Started,
    Paused,
    Completed,
    Canceled,
}

impl ProjectStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Backlog => "backlog",
            Self::Planned => "planned",
            Self::Started => "started",
            Self::Paused => "paused",
            Self::Completed => "completed",
            Self::Canceled => "canceled",
        }
    }
}

/// A Task's tracker disposition.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Disposition {
    #[serde(deserialize_with = "Option::deserialize")]
    pub planning_state: Option<String>,
    pub planning_completed: i64,
    #[serde(deserialize_with = "Option::deserialize")]
    pub planning_completed_at: Option<String>,
}
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct CommentContent {
    pub body: String,
    pub author: crate::comment::TaskCommentAuthor,
    #[serde(deserialize_with = "Option::deserialize")]
    pub created_at: Option<String>,
}

/// The Task's current published pull request.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct PublishedPullRequest {
    pub number: u32,
    pub url: String,
    pub phase: PublishedPrPhase,
    #[serde(deserialize_with = "Option::deserialize")]
    pub merged_at: Option<i64>,
}

impl PublishedPullRequest {
    pub fn loses_merge_time_from(&self, previous: Option<&Self>) -> bool {
        self.merged_at.is_none()
            && previous.is_some_and(|old| old.merged_at.is_some() && self.same_publication(old))
    }

    pub fn same_publication(&self, other: &Self) -> bool {
        self.number == other.number && self.url == other.url && self.phase == other.phase
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum PublishedPrPhase {
    Open,
    Merged,
    Abandoned,
}

impl PublishedPrPhase {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Open => "open",
            Self::Merged => "merged",
            Self::Abandoned => "abandoned",
        }
    }
}

macro_rules! plan_fields {
    ($name:ident; $(($variant:ident, $field:literal, $value:ty)),* $(,)?) => {
        #[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
        #[serde(tag = "field", content = "value")]
        pub enum $name {
            $(#[serde(rename = $field)] $variant($value),)*
        }
        impl $name {
            pub fn knows_field(name: &str) -> bool {
                matches!(name, $($field)|*)
            }

            /// The typed variant is also its portable conflict key.
            pub fn field(&self) -> &'static str {
                match self { $(Self::$variant(_) => $field,)* }
            }
            pub fn value(&self) -> serde_json::Result<Value> {
                match self { $(Self::$variant(v) => serde_json::to_value(v),)* }
            }

        }
    }
}
plan_fields! {
    WorkValue;
    (WaveName, "wave_name", String),
    (WaveParent, "wave_parent", Option<String>),
    // Captured only once a Wave is removed, so live Waves exchange as before.
    (WaveRetired, "wave_retired", Option<i64>),
    (MemoryOwner, "memory_owner", crate::id::WorkId),
    // A note is its text; its first line reads as the heading.
    (MemoryText, "memory_text", String),
    (MemoryRetiredAt, "memory_retired_at", Option<i64>),
    (MemorySource, "memory_source", String),
    (MemoryCreatedAt, "memory_created_at", i64),
    (ProjectWave, "project_wave", String),
    (ProjectLinearId, "project_linear_id", Option<String>),
    (ProjectSlug, "project_slug", Option<String>),
    (ProjectName, "project_name", Option<String>),
    (ProjectSummary, "project_summary", String),
    (ProjectDescription, "project_description", Option<String>),
    (ProjectStatus, "project_status", ProjectStatus),
    (ProjectRank, "project_rank", u32),
    (ProjectInitiatives, "project_initiatives", Vec<String>),
    (ProjectTeams, "project_teams", Vec<String>),
    (TaskProject, "task_project", Option<String>),
    // The Task this one was filed from.
    (TaskParent, "task_parent", Option<String>),
    (TaskLinearId, "task_linear_id", Option<String>),
    (TaskIdentifier, "task_identifier", Option<String>),
    (TaskTitle, "task_title", Option<String>),
    (TaskDescription, "task_description", Option<String>),
    (TaskRank, "task_rank", u32),
    (TaskAssignee, "task_assignee", Option<String>),
    (TaskDueDate, "task_due_date", Option<String>),
    (TaskDeletedAt, "task_deleted_at", Option<i64>),
    (TaskUrl, "task_url", Option<String>),
    (TaskBranch, "task_branch", Option<String>),
    (TaskTeam, "task_team", Option<String>),
    (TaskPullRequest, "task_pull_request", PublishedPullRequest),
    (CommentTask, "comment_task", String),
    (Disposition, "disposition", Disposition),
    (CommentContent, "comment_content", CommentContent),
}

/// Provider identity is immutable. Relinking retires the old link and
/// creates another record with its own ID.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct LinkBinding {
    pub domain: String,
    pub provider: String,
    pub external_kind: String,
    pub external_id: String,
}

/// One Machine's measurement for a UTC day, Work, Skill and agent.
/// A zero-turn value retracts a bucket whose attributed turns moved.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct UsageRollupState {
    pub turn_count: i64,
    pub priced_turns: i64,
    pub metered_turns: i64,
    pub input_tokens: i64,
    pub cached_input_tokens: i64,
    pub cache_write_tokens: i64,
    pub output_tokens: i64,
    pub reasoning_tokens: i64,
    #[serde(deserialize_with = "Option::deserialize")]
    pub cost_usd: Option<f64>,
    #[serde(default)]
    pub routed_turns: i64,
    #[serde(default)]
    pub fallback_turns: i64,
}

plan_fields! {
    PlanField;
    (Parent, "parent_id", Option<crate::id::WorkId>),
    (ShortName, "short_name", Option<String>),
    (Title, "title", Option<String>),
    (Description, "description", Option<String>),
    (Rank, "rank", u32),
    (Assignee, "assignee", Option<String>),
    (DueDate, "due_date", Option<String>),
    (DeletedAt, "deleted_at", Option<i64>),
    (Branch, "branch", Option<String>),
    (Status, "status", Option<String>),
    (EndedAt, "ended_at", Option<i64>),
    (EndReason, "end_reason", Option<String>),
    (SupersededBy, "superseded_by_id", Option<crate::id::WorkId>),
    (Follows, "follows", crate::contract::WorkFollows),
    (PullRequest, "pull_request", PublishedPullRequest),
    (RemoteUrl, "remote_url", Option<String>),
    (SettingOwner, "setting_owner", WorkId),
    (SettingValue, "value", Option<Value>),
    (UsageRollup, "usage_rollup", UsageRollupState),
    (UsageHourlyRollup, "usage_hourly_rollup", UsageRollupState),
    (LinkOwner, "work_id", crate::id::WorkId),
    (Binding, "binding", LinkBinding),
    (ExternalIdentifier, "external_identifier", Option<String>),
    (ExternalUrl, "external_url", Option<String>),
    (ExternalScope, "external_scope_id", Option<String>),
    (LinkConfig, "config_json", Option<serde_json::Map<String, Value>>),
    (UnlinkedAt, "unlinked_at", Option<i64>),
    (MemoryOwner, "memory_owner", crate::id::WorkId),
    (MemoryText, "memory_text", String),
    (MemoryRetiredAt, "memory_retired_at", Option<i64>),
    (MemorySource, "memory_source", String),
    (MemoryCreatedAt, "memory_created_at", i64),
    (CommentTask, "comment_task", crate::id::WorkId),
    (CommentContent, "comment_content", CommentContent),
}

impl PlanField {
    pub fn kind(&self) -> PlanRecordKind {
        use PlanField::*;
        match self {
            Parent(_) | ShortName(_) | Title(_) | Description(_) | Rank(_) | Assignee(_)
            | DueDate(_) | DeletedAt(_) | Branch(_) | Status(_) | EndedAt(_) | EndReason(_)
            | SupersededBy(_) | Follows(_) | PullRequest(_) | RemoteUrl(_) => PlanRecordKind::Work,
            SettingOwner(_) | SettingValue(_) => PlanRecordKind::WorkSetting,
            UsageRollup(_) => PlanRecordKind::UsageDailyRollup,
            UsageHourlyRollup(_) => PlanRecordKind::UsageHourlyRollup,
            LinkOwner(_)
            | Binding(_)
            | ExternalIdentifier(_)
            | ExternalUrl(_)
            | ExternalScope(_)
            | LinkConfig(_)
            | UnlinkedAt(_) => PlanRecordKind::WorkLink,
            MemoryOwner(_) | MemoryText(_) | MemoryRetiredAt(_) | MemorySource(_)
            | MemoryCreatedAt(_) => PlanRecordKind::WorkMemory,
            CommentTask(_) | CommentContent(_) => PlanRecordKind::Comment,
        }
    }
}

impl WorkValue {
    pub fn canonicalize(&mut self) -> Result<(), DurableDataError> {
        use crate::id::{canonical_prefixed, canonical_task_identifier, canonical_uuid};
        match self {
            Self::WaveParent(v)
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
            Self::CommentTask(v) | Self::TaskParent(Some(v)) => {
                *v = canonical_prefixed(&canonical_uuid(v), "task_");
            }
            Self::TaskIdentifier(Some(v)) => *v = canonical_task_identifier(v),
            Self::ProjectInitiatives(values) | Self::ProjectTeams(values) => {
                let mut seen = std::collections::BTreeMap::new();
                for value in values {
                    let canonical = canonical_uuid(value);
                    if let Some(original) = seen.insert(canonical.clone(), value.clone()) {
                        if original != *value {
                            return Err(DurableDataError::InvalidId(format!(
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
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::{
        PlanChangesRequest, PlanField, PlanRecord, PlanRecordId, PlanRecordKind,
        PLAN_PROTOCOL_VERSION,
    };

    #[test]
    fn work_review_fields_require_an_explicit_merge_time() {
        let mut wire: serde_json::Value = serde_json::from_str(include_str!(
            "../../../tests/fixtures/dto/plan_work_review.json"
        ))
        .unwrap();
        let record: PlanRecord = serde_json::from_value(wire.clone()).unwrap();
        record.decode().unwrap();
        assert_eq!(serde_json::to_value(record).unwrap(), wire);
        wire["fields"][1]["value"]
            .as_object_mut()
            .unwrap()
            .remove("merged_at");
        assert!(serde_json::from_value::<PlanRecord>(wire).is_err());
    }

    #[test]
    fn usage_rollup_preserves_an_explicit_unpriced_cost_on_the_wire() {
        for fixture in [
            include_str!("../../../tests/fixtures/dto/plan_usage_daily_rollup.json"),
            include_str!("../../../tests/fixtures/dto/plan_usage_hourly_rollup.json"),
        ] {
            let mut wire: serde_json::Value = serde_json::from_str(fixture).unwrap();
            let record: PlanRecord = serde_json::from_value(wire.clone()).unwrap();
            record.decode().unwrap();
            assert_eq!(serde_json::to_value(record).unwrap(), wire);
            wire["fields"][0]["value"]
                .as_object_mut()
                .unwrap()
                .remove("cost_usd");
            assert!(serde_json::from_value::<PlanRecord>(wire).is_err());
        }
    }

    #[test]
    fn hourly_ids_require_exact_utc_hours_and_portable_dimensions() {
        let record: PlanRecord = serde_json::from_str(include_str!(
            "../../../tests/fixtures/dto/plan_usage_hourly_rollup.json"
        ))
        .unwrap();
        for bad in [
            "2026-12-05",
            "2026-12-05T24:00:00Z",
            "2026-12-05T13:01:00Z",
            "2026-12-05T13:00:00+00:00",
            "2026-02-30T13:00:00Z",
        ] {
            let id = record.id.replace("2026-12-05T13:00:00Z", bad);
            assert!(PlanRecordId::parse(record.kind, &id).is_err());
        }
        assert!(PlanRecordId::parse(PlanRecordKind::UsageDailyRollup, &record.id).is_err());
        for label in [
            "implement",
            "claude:opus",
            "6a270ff8-8482-5c54-9ba6-23d2786d9769",
        ] {
            let id = record.id.replace(label, "/local/path");
            assert!(PlanRecordId::parse(record.kind, &id).is_err());
        }
    }

    #[test]
    fn plan_pages_require_a_cursor_key_and_reject_unknown_fields() {
        let mut request = json!({
            "protocol_version": PLAN_PROTOCOL_VERSION,
            "scope": {"kind": "repository", "work_id": "repo_33333333333333333333333333333333"},
            "since": null
        });
        serde_json::from_value::<PlanChangesRequest>(request.clone()).unwrap();
        request.as_object_mut().unwrap().remove("since");
        assert!(serde_json::from_value::<PlanChangesRequest>(request).is_err());

        let mut record = json!({
            "kind": "work",
            "id": "task_11111111111111111111111111111111",
            "fields": [{"field": "description", "value": null}]
        });
        let clear = serde_json::from_value::<PlanRecord>(record.clone()).unwrap();
        assert_eq!(clear.fields, [PlanField::Description(None)]);
        record["fields"][0]["field"] = json!("unknown_field");
        assert!(serde_json::from_value::<PlanRecord>(record).is_err());
    }

    #[test]
    fn plan_ids_accept_existing_spellings_but_not_other_domains() {
        use PlanRecordKind::*;
        let uuid = "abcdef12-3456-4789-8123-456789abcdef";
        for (kind, spelling) in [
            (Work, uuid.to_owned()),
            (Work, format!("task_{uuid}")),
            (Work, format!("proj_{uuid}")),
            (Work, format!("repo_{uuid}")),
            (WorkLink, format!("link_{uuid}")),
            (WorkLink, format!("link_task_{uuid}")),
            (WorkLink, format!("link_proj_{uuid}")),
            (WorkLink, format!("link_{uuid}_initiative")),
            (WorkMemory, format!("mem_{uuid}")),
            (Comment, uuid.to_owned()),
            (Comment, "1204429107704617".into()),
        ] {
            let id = PlanRecordId::parse(kind, &spelling).unwrap();
            assert_eq!(id.kind(), kind);
            assert_eq!(id.as_str(), spelling);
        }
        for (kind, spelling) in [
            (Work, format!("mem_{uuid}")),
            (Work, format!("link_{uuid}")),
            (Work, format!("home_{uuid}")),
            (WorkLink, format!("link_home_{uuid}")),
            (WorkLink, format!("link_mem_{uuid}")),
            (WorkMemory, uuid.to_owned()),
            (WorkMemory, format!("task_{uuid}")),
            (Comment, format!("task_{uuid}")),
            (Comment, "opaque".into()),
            (Comment, String::new()),
        ] {
            assert!(
                PlanRecordId::parse(kind, &spelling).is_err(),
                "{kind:?} {spelling}"
            );
        }
    }

    #[test]
    fn decoding_a_record_identifies_invalid_ids_empty_fields_wrong_kinds_and_repeats() {
        let mut record = PlanRecord {
            kind: PlanRecordKind::Work,
            id: "TASK_ABCDEF12345647898123456789ABCDEF".into(),
            fields: vec![PlanField::Description(None)],
        };
        let decoded = record.decode().unwrap();
        assert_eq!(
            decoded.id().as_str(),
            "task_abcdef12345647898123456789abcdef"
        );
        assert_eq!(decoded.wire_id(), record.id);
        for (fields, reason) in [
            (vec![], "has no fields"),
            (
                vec![PlanField::MemoryText("memo".into())],
                "carries a field of another kind",
            ),
            (
                vec![
                    PlanField::Description(None),
                    PlanField::Description(Some("again".into())),
                ],
                "repeats a field",
            ),
        ] {
            record.fields = fields;
            assert_eq!(
                record.decode().unwrap_err().to_string(),
                format!("Work {} {reason}", record.id),
            );
        }
        record.id = "mem_abcdef12345647898123456789abcdef".into();
        record.fields = vec![PlanField::Title(None)];
        assert_eq!(
            record.decode().unwrap_err().to_string(),
            format!("Work {} has an invalid ID for its kind", record.id),
        );
    }
}
