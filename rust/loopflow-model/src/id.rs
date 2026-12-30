use std::fmt;
use std::str::FromStr;

use uuid::Uuid;

use crate::durable::{ProjectId, RepositoryId, WorkRef};

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("invalid id: {0}")]
pub struct IdError(String);

/// Fold only a structured UUID's ASCII case, retaining its accepted punctuation.
pub fn canonical_uuid(value: &str) -> String {
    let lower = value.to_ascii_lowercase();
    if Uuid::parse_str(&lower).is_ok() {
        lower
    } else {
        value.to_owned()
    }
}

/// Canonicalize only a recognized prefixed UUID; historical values remain intact.
pub fn canonical_prefixed(value: &str, prefix: &str) -> String {
    let lower = value.to_ascii_lowercase();
    if lower
        .strip_prefix(prefix)
        .is_some_and(|suffix| Uuid::parse_str(suffix).is_ok())
    {
        lower
    } else {
        value.to_owned()
    }
}

pub fn canonical_session(value: &str) -> String {
    let lower = value.to_ascii_lowercase();
    let hex = lower.strip_prefix("session_").unwrap_or(&lower);
    if hex.len() == 32 && hex.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        lower
    } else {
        value.to_owned()
    }
}

pub fn canonical_task_identifier(value: &str) -> String {
    if let Some((team, number)) = value.rsplit_once('-') {
        if team.eq_ignore_ascii_case("lf")
            && !number.is_empty()
            && number.bytes().all(|byte| byte.is_ascii_hexdigit())
        {
            return value.to_ascii_lowercase();
        }
        if !team.is_empty()
            && team.bytes().all(|byte| byte.is_ascii_alphanumeric())
            && !number.is_empty()
            && number.bytes().all(|byte| byte.is_ascii_digit())
        {
            return value.to_ascii_uppercase();
        }
    }
    value.to_owned()
}

/// A Work address spelled in each identity domain it may name.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorkSelector<'a> {
    pub input: &'a str,
    pub exact_id: Option<WorkId>,
    pub external_id: String,
    pub external_identifier: String,
    /// An abbreviated Work ID, also accepting the released Task spellings.
    pub local_prefix: Option<String>,
}

impl<'a> WorkSelector<'a> {
    pub fn parse(value: &'a str) -> Self {
        let lower = value.to_ascii_lowercase();
        let hex = lower
            .strip_prefix("lf-")
            .or_else(|| lower.strip_prefix("task_"))
            .unwrap_or(&lower);
        Self {
            input: value,
            exact_id: WorkId::parse(value).ok(),
            external_id: canonical_uuid(value),
            external_identifier: canonical_task_identifier(value),
            local_prefix: ((4..=32).contains(&hex.len())
                && hex.bytes().all(|byte| byte.is_ascii_hexdigit()))
            .then(|| hex.to_owned()),
        }
    }

    /// A flat name or a path made from relative name segments.
    pub fn name_address(&self) -> Option<&'a str> {
        work_path_segments(self.input).map(|_| self.input)
    }

    /// The abbreviated address in the punctuation used by bare UUIDs.
    pub fn uuid_prefix(&self) -> Option<String> {
        let prefix = self.local_prefix.as_deref()?;
        Some(
            [8, 4, 4, 4, 12]
                .into_iter()
                .scan(prefix, |remaining, len| {
                    if remaining.is_empty() {
                        return None;
                    }
                    let (part, rest) = remaining.split_at(remaining.len().min(len));
                    *remaining = rest;
                    Some(part)
                })
                .collect::<Vec<_>>()
                .join("-"),
        )
    }

    pub fn matches(&self, value: &str) -> bool {
        self.exact_id
            .as_ref()
            .is_some_and(|id| value == id.as_str())
            || value == self.external_id
            || value == self.external_identifier
    }
}

/// Split a relative Work path, rejecting any segment that can change its root.
pub fn work_path_segments(path: &str) -> Option<impl DoubleEndedIterator<Item = &str>> {
    let segments = path.split('/');
    (!path.contains(['\\', '\0'])
        && segments
            .clone()
            .all(|part| !part.trim().is_empty() && !matches!(part, "." | "..")))
    .then_some(segments)
}

pub fn deserialize_uuid<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<String, D::Error> {
    let value = <String as serde::Deserialize>::deserialize(deserializer)?;
    Ok(canonical_uuid(&value))
}

/// Historical follow-through references name a local Task or a Linear issue.
pub fn deserialize_task_or_uuid<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<String, D::Error> {
    let value = <String as serde::Deserialize>::deserialize(deserializer)?;
    Ok(canonical_prefixed(&canonical_uuid(&value), "task_"))
}

pub fn deserialize_uuid_option<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<Option<String>, D::Error> {
    let value = <Option<String> as serde::Deserialize>::deserialize(deserializer)?;
    Ok(value.map(|value| canonical_uuid(&value)))
}

pub fn deserialize_uuid_vec<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<Vec<String>, D::Error> {
    let values = <Vec<String> as serde::Deserialize>::deserialize(deserializer)?;
    let mut seen = std::collections::BTreeMap::new();
    values
        .into_iter()
        .map(|value| {
            let canonical = canonical_uuid(&value);
            if let Some(original) = seen.insert(canonical.clone(), value.clone()) {
                if original != value {
                    return Err(serde::de::Error::custom(format!(
                        "canonical identity collision: {original} / {value}"
                    )));
                }
            }
            Ok(canonical)
        })
        .collect()
}

pub fn deserialize_task_identifier<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<String, D::Error> {
    let value = <String as serde::Deserialize>::deserialize(deserializer)?;
    Ok(canonical_task_identifier(&value))
}

#[macro_export]
macro_rules! prefixed_uuid_id {
    (@base $name:ident, $prefix:literal, $error:ty, $invalid:path $(, $extra:ident)*) => {
        #[derive($($extra,)* Debug, Clone, PartialEq, Eq, Hash, serde::Serialize, schemars::JsonSchema)]
        #[serde(transparent)]
        pub struct $name(String);

        impl $name {
            pub fn new() -> Self {
                Self(format!("{}{}", $prefix, uuid::Uuid::new_v4().simple()))
            }

            pub fn parse(value: &str) -> Result<Self, $error> {
                let canonical = value.to_ascii_lowercase();
                let suffix = canonical
                    .strip_prefix($prefix)
                    .ok_or_else(|| $invalid(format!("expected {} id", $prefix)))?;
                uuid::Uuid::parse_str(suffix).map_err(|error| $invalid(error.to_string()))?;
                Ok(Self(canonical))
            }

            pub fn as_str(&self) -> &str {
                &self.0
            }
        }

        impl Default for $name {
            fn default() -> Self {
                Self::new()
            }
        }

        impl std::fmt::Display for $name {
            fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                formatter.write_str(&self.0)
            }
        }

        impl std::str::FromStr for $name {
            type Err = $error;
            fn from_str(value: &str) -> Result<Self, Self::Err> {
                Self::parse(value)
            }
        }
    };
    ($name:ident, $prefix:literal, $error:ty, $invalid:path, lenient) => {
        $crate::prefixed_uuid_id!(@base $name, $prefix, $error, $invalid);
        impl $name {
            /// Released serde accepted historical strings; normalize without narrowing that contract.
            #[allow(dead_code)] // Only some domains adapt unparsed store or wire values.
            pub fn from_raw(value: impl Into<String>) -> Self {
                Self($crate::id::canonical_prefixed(&value.into(), $prefix))
            }
        }

        impl<'de> serde::Deserialize<'de> for $name {
            fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
                let value = <String as serde::Deserialize>::deserialize(deserializer)?;
                Ok(Self::from_raw(value))
            }
        }
    };
    ($name:ident, $prefix:literal, $error:ty, $invalid:path) => {
        $crate::prefixed_uuid_id!(@base $name, $prefix, $error, $invalid, PartialOrd, Ord);
        $crate::prefixed_uuid_id!(@strict_traits $name);
    };
    (@strict_traits $name:ident) => {
        impl From<$name> for String {
            fn from(id: $name) -> Self {
                id.0
            }
        }

        impl<'de> serde::Deserialize<'de> for $name {
            fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
            where
                D: serde::Deserializer<'de>,
            {
                let value = <String as serde::Deserialize>::deserialize(deserializer)?;
                value.parse().map_err(serde::de::Error::custom)
            }
        }

        impl rusqlite::ToSql for $name {
            fn to_sql(&self) -> rusqlite::Result<rusqlite::types::ToSqlOutput<'_>> {
                Ok(rusqlite::types::ToSqlOutput::from(self.0.as_str()))
            }
        }

        impl rusqlite::types::FromSql for $name {
            fn column_result(
                value: rusqlite::types::ValueRef<'_>,
            ) -> rusqlite::types::FromSqlResult<Self> {
                value
                    .as_str()?
                    .parse()
                    .map_err(|error| rusqlite::types::FromSqlError::Other(Box::new(error)))
            }
        }
    };
}
pub use crate::prefixed_uuid_id;

prefixed_uuid_id!(PullRequestId, "pr_", IdError, IdError, lenient);
prefixed_uuid_id!(LandingId, "landing_", IdError, IdError, lenient);
prefixed_uuid_id!(WorkspaceId, "ws_", IdError, IdError, lenient);
prefixed_uuid_id!(RunId, "run_", IdError, IdError, lenient);
prefixed_uuid_id!(RunStepId, "step_", IdError, IdError, lenient);
prefixed_uuid_id!(StopId, "stop_", IdError, IdError, lenient);
prefixed_uuid_id!(SteerOriginId, "origin_", IdError, IdError, lenient);

macro_rules! uuid_id {
    ($name:ident) => {
        uuid_id!($name, []);
        impl $name {
            pub fn new() -> Self {
                Self(Uuid::new_v4().to_string())
            }
        }
    };
    ($name:ident, [$($prefix:literal),*]) => {
        #[derive(Debug, Clone, PartialEq, Eq, Hash, schemars::JsonSchema)]
        pub struct $name(String);

        impl $name {
            pub fn parse(value: &str) -> Result<Self, IdError> {
                let canonical = value.to_ascii_lowercase();
                let prefixes: &[&str] = &[$($prefix),*];
                let uuid = prefixes
                    .iter()
                    .find_map(|&prefix| canonical.strip_prefix(prefix))
                    .unwrap_or(&canonical);
                Uuid::parse_str(uuid).map_err(|error| IdError(error.to_string()))?;
                Ok(Self(canonical))
            }

            pub fn as_str(&self) -> &str {
                &self.0
            }
        }

        impl Default for $name {
            fn default() -> Self {
                Self::new()
            }
        }

        impl fmt::Display for $name {
            fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
                formatter.write_str(&self.0)
            }
        }

        impl FromStr for $name {
            type Err = IdError;

            fn from_str(value: &str) -> Result<Self, Self::Err> {
                Self::parse(value)
            }
        }

        impl serde::Serialize for $name {
            fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
            where
                S: serde::Serializer,
            {
                serializer.serialize_str(&self.0)
            }
        }

        prefixed_uuid_id!(@strict_traits $name);
    };
}

// Work keeps every previously assigned identity. It mints bare UUIDs.
uuid_id!(WorkId, ["repo_", "proj_", "task_"]);

// The tracker receives the creation UUID without a prefix. Reserve part of
// UUIDv8 for new filings so tracker-only imports can recover the Work ID and
// still derive the released task_ ID for older tracker items.
const WORK_CREATION_MARKER: &[u8; 4] = b"lfw\0";

impl WorkId {
    pub fn new() -> Self {
        let mut bytes = *Uuid::new_v4().as_bytes();
        bytes[12..].copy_from_slice(WORK_CREATION_MARKER);
        Self(
            uuid::Builder::from_custom_bytes(bytes)
                .into_uuid()
                .to_string(),
        )
    }

    /// The provider carries the UUID used by locally authored Work.
    pub fn from_issue(id: &str) -> Self {
        let uuid = Uuid::parse_str(id).unwrap_or_else(|_| {
            Uuid::new_v5(
                &Uuid::NAMESPACE_URL,
                format!("https://linear.app/issue/{id}").as_bytes(),
            )
        });
        Self::from_issue_uuid(uuid)
    }

    pub fn from_issue_uuid(uuid: Uuid) -> Self {
        if uuid.get_version() == Some(uuid::Version::Custom)
            && uuid.get_variant() == uuid::Variant::RFC4122
            && uuid.as_bytes()[12..] == *WORK_CREATION_MARKER
        {
            Self(uuid.to_string())
        } else {
            Self(format!("task_{}", uuid.simple()))
        }
    }

    /// UUIDv5 in NAMESPACE_URL for "loopflow/personal-root".
    pub const PERSONAL_ROOT_ID: &'static str = "6a270ff8-8482-5c54-9ba6-23d2786d9769";

    pub fn personal_root() -> Self {
        Self(Self::PERSONAL_ROOT_ID.into())
    }

    /// Convert a repository-shaped ID when the Work row is not available.
    pub fn to_repository_id(&self) -> Option<RepositoryId> {
        self.as_str().parse().ok()
    }
}
uuid_id!(WaveId);

macro_rules! work_id_from {
    ($ty:ty) => {
        impl From<$ty> for WorkId {
            fn from(id: $ty) -> Self {
                Self(id.into())
            }
        }

        impl From<&$ty> for WorkId {
            fn from(id: &$ty) -> Self {
                Self(id.as_str().to_owned())
            }
        }
    };
}

work_id_from!(WaveId);
work_id_from!(RepositoryId);
work_id_from!(ProjectId);

impl From<WorkRef> for WorkId {
    fn from(work: WorkRef) -> Self {
        match work {
            WorkRef::Repository(id) => id.into(),
            WorkRef::Wave(id) => id.into(),
            WorkRef::Project(id) => id.into(),
            WorkRef::Task(id) => id,
        }
    }
}

impl From<&WorkRef> for WorkId {
    fn from(work: &WorkRef) -> Self {
        Self(work.id().to_owned())
    }
}

uuid_id!(TraceId);
uuid_id!(LfProcessId);
// One PTY a holder keeps, for its whole life. Not a Process; never reused.
uuid_id!(TerminalId);
uuid_id!(AgentProcessId);
uuid_id!(SteerId);

// One claim, not a Process identity. Never reused after attachment transfer.
uuid_id!(AttachmentToken);

/// Loopflow-owned conversation identity. Native provider conversations use AgentSessionId.
#[derive(
    Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, serde::Serialize, schemars::JsonSchema,
)]
#[serde(transparent)]
pub struct LfSessionId(String);

impl LfSessionId {
    pub fn as_str(&self) -> &str {
        &self.0
    }
}
impl From<String> for LfSessionId {
    fn from(value: String) -> Self {
        Self(canonical_session(&value))
    }
}
impl From<&str> for LfSessionId {
    fn from(value: &str) -> Self {
        Self(canonical_session(value))
    }
}
impl From<LfSessionId> for String {
    fn from(value: LfSessionId) -> Self {
        value.0
    }
}
impl PartialEq<str> for LfSessionId {
    fn eq(&self, other: &str) -> bool {
        self.0 == other
    }
}
impl PartialEq<&str> for LfSessionId {
    fn eq(&self, other: &&str) -> bool {
        self.0 == *other
    }
}
impl PartialEq<String> for LfSessionId {
    fn eq(&self, other: &String) -> bool {
        self.0 == *other
    }
}
impl std::ops::Deref for LfSessionId {
    type Target = str;
    fn deref(&self) -> &str {
        self.as_str()
    }
}
impl fmt::Display for LfSessionId {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(self.as_str())
    }
}
impl<'de> serde::Deserialize<'de> for LfSessionId {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let value = <String as serde::Deserialize>::deserialize(deserializer)?;
        Ok(Self::from(value))
    }
}
impl rusqlite::ToSql for LfSessionId {
    fn to_sql(&self) -> rusqlite::Result<rusqlite::types::ToSqlOutput<'_>> {
        Ok(self.as_str().into())
    }
}
impl rusqlite::types::FromSql for LfSessionId {
    fn column_result(value: rusqlite::types::ValueRef<'_>) -> rusqlite::types::FromSqlResult<Self> {
        Ok(Self::from(value.as_str()?))
    }
}

/// A provider-owned conversation id. Opaque vendor bytes, never an lf identity.
#[derive(
    Debug,
    Clone,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Hash,
    serde::Serialize,
    serde::Deserialize,
    schemars::JsonSchema,
)]
#[serde(transparent)]
pub struct AgentSessionId(String);

impl AgentSessionId {
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl From<String> for AgentSessionId {
    fn from(value: String) -> Self {
        Self(value)
    }
}

impl From<&str> for AgentSessionId {
    fn from(value: &str) -> Self {
        Self(value.to_owned())
    }
}

impl fmt::Display for AgentSessionId {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(self.as_str())
    }
}

impl rusqlite::ToSql for AgentSessionId {
    fn to_sql(&self) -> rusqlite::Result<rusqlite::types::ToSqlOutput<'_>> {
        Ok(self.as_str().into())
    }
}

impl rusqlite::types::FromSql for AgentSessionId {
    fn column_result(value: rusqlite::types::ValueRef<'_>) -> rusqlite::types::FromSqlResult<Self> {
        Ok(Self::from(value.as_str()?))
    }
}

#[cfg(test)]
mod tests {
    use super::{
        work_path_segments, AgentProcessId, AgentSessionId, LfProcessId, TraceId, WaveId, WorkId,
    };

    #[test]
    fn work_scope_ids_validate_json_and_sql_before_conversion() {
        use super::{ProjectId, RepositoryId, WorkRef};
        let db = rusqlite::Connection::open_in_memory().unwrap();
        for bad in [
            "github.com/acme/app",
            "repo_bad",
            "proj_bad",
            WorkId::PERSONAL_ROOT_ID,
        ] {
            assert!(serde_json::from_value::<RepositoryId>(bad.into()).is_err());
            assert!(serde_json::from_value::<ProjectId>(bad.into()).is_err());
            assert!(db
                .query_row("SELECT ?1", [bad], |r| r.get::<_, RepositoryId>(0))
                .is_err());
            assert!(db
                .query_row("SELECT ?1", [bad], |r| r.get::<_, ProjectId>(0))
                .is_err());
        }
        let repo = RepositoryId::new();
        let saved: RepositoryId = db.query_row("SELECT ?1", [&repo], |r| r.get(0)).unwrap();
        assert_eq!(saved, repo);
        let wave = WaveId::new();
        let project = ProjectId::for_wave(&wave);
        assert!(project.made_as(wave.as_str()));
        for work in [
            WorkRef::Repository(repo),
            WorkRef::Project(project),
            WorkRef::Wave(wave),
            WorkRef::Task(WorkId::new()),
        ] {
            let expected = WorkId::parse(work.id()).unwrap();
            assert_eq!(WorkId::from(&work), expected);
            assert_eq!(WorkId::from(work), expected);
        }
    }

    #[test]
    fn work_ids_keep_saved_identities() {
        let uuid = "FFFFFFFF-FFFF-4FFF-8FFF-FFFFFFFFFFFF";
        let conn = rusqlite::Connection::open_in_memory().unwrap();
        for prefix in ["", "REPO_", "PROJ_", "TASK_"] {
            let input = format!("{prefix}{uuid}");
            let id: WorkId = serde_json::from_value(input.clone().into()).unwrap();
            assert_eq!(
                serde_json::to_value(&id).unwrap(),
                input.to_ascii_lowercase()
            );
            let saved: WorkId = conn
                .query_row("SELECT ?1", [&id], |row| row.get(0))
                .unwrap();
            assert_eq!(saved, id);
            let repository = id.to_repository_id();
            assert_eq!(
                repository.as_ref().map(|id| id.as_str()),
                (prefix == "REPO_").then_some(id.as_str())
            );
        }
        assert!(WorkId::parse(&format!("home_{uuid}")).is_err());
    }

    #[test]
    fn tracker_import_preserves_new_work_and_prefixes_legacy_issues() {
        let work = WorkId::new();
        let creation = uuid::Uuid::parse_str(work.as_str()).unwrap();
        assert_eq!(creation.get_version_num(), 8);
        assert_eq!(&creation.as_bytes()[12..], b"lfw\0");
        assert_eq!(WorkId::from_issue(work.as_str()), work);

        let issue = uuid::Uuid::new_v4();
        assert_eq!(
            WorkId::from_issue_uuid(issue).as_str(),
            format!("task_{}", issue.simple())
        );
    }

    #[test]
    fn work_paths_keep_names_under_the_current_scope() {
        for input in [
            "/platform",
            "platform/",
            "platform//sync",
            "../sync",
            "platform/./sync",
            "platform\\sync",
            "platform/\0sync",
            "platform/ ",
        ] {
            assert!(work_path_segments(input).is_none(), "{input:?}");
        }
        let segments = work_path_segments("platform/sync")
            .unwrap()
            .collect::<Vec<_>>();
        assert_eq!(segments, ["platform", "sync"]);
        assert_eq!(work_path_segments("sync").unwrap().next(), Some("sync"));
    }

    #[test]
    fn agent_session_preserves_opaque_provider_bytes_in_json_and_sql() {
        let id = AgentSessionId::from("session_vendor:Case-Sensitive/01");
        let json = serde_json::to_string(&id).unwrap();
        assert_eq!(json, r#""session_vendor:Case-Sensitive/01""#);
        assert_eq!(serde_json::from_str::<AgentSessionId>(&json).unwrap(), id);
        let db = rusqlite::Connection::open_in_memory().unwrap();
        let saved: AgentSessionId = db.query_row("SELECT ?1", [&id], |row| row.get(0)).unwrap();
        assert_eq!(saved, id);
    }

    #[test]
    fn ids_round_trip_as_uuid_strings() {
        let wave = WaveId::new();
        let encoded = serde_json::to_string(&wave).unwrap();
        assert_eq!(serde_json::from_str::<WaveId>(&encoded).unwrap(), wave);

        let _trace = TraceId::new();
        let _process = LfProcessId::new();

        let agent = AgentProcessId::new();
        let encoded = serde_json::to_string(&agent).unwrap();
        assert_eq!(
            serde_json::from_str::<AgentProcessId>(&encoded).unwrap(),
            agent
        );
        let conn = rusqlite::Connection::open_in_memory().unwrap();
        let stored: AgentProcessId = conn.query_row("SELECT ?1", [&agent], |r| r.get(0)).unwrap();
        assert_eq!(stored, agent);
    }
}
