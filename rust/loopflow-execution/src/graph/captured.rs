//! The three shapes persisted in a Run's Graph. Only frozen definitions store
//! the full prompt. The other two follow the installed builtin at launch.
use serde::{Deserialize, Deserializer, Serialize, Serializer};

use super::{OccurrenceSettings, Skill, SkillOrigin};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CapturedSkill {
    Builtin {
        name: String,
        occurrence: Option<Box<OccurrenceSettings>>,
    },
    BuiltinExtension {
        name: String,
        occurrence: Option<Box<OccurrenceSettings>>,
        source: SkillOrigin,
        body: String,
    },
    Frozen(Box<Skill>),
}

impl CapturedSkill {
    pub fn builtin(name: &str) -> Self {
        Self::Builtin {
            name: name.to_owned(),
            occurrence: None,
        }
    }

    pub fn name(&self) -> &str {
        match self {
            Self::Builtin { name, .. } | Self::BuiltinExtension { name, .. } => name,
            Self::Frozen(skill) => &skill.name,
        }
    }

    pub fn occurrence(&self) -> Option<&OccurrenceSettings> {
        match self {
            Self::Builtin { occurrence, .. } | Self::BuiltinExtension { occurrence, .. } => {
                occurrence.as_deref()
            }
            Self::Frozen(skill) => skill.occurrence.as_deref(),
        }
    }

    pub(crate) fn occurrence_mut(&mut self) -> &mut Option<Box<OccurrenceSettings>> {
        match self {
            Self::Builtin { occurrence, .. } | Self::BuiltinExtension { occurrence, .. } => {
                occurrence
            }
            Self::Frozen(skill) => &mut skill.occurrence,
        }
    }
}

// The addendum lives under source.body in existing Run and Task Graph JSON.
#[derive(Serialize, Deserialize)]
struct Extension<S, B> {
    #[serde(flatten)]
    source: S,
    body: B,
}

impl Serialize for CapturedSkill {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        use serde::ser::SerializeMap;
        if let Self::Frozen(skill) = self {
            return skill.serialize(serializer);
        }
        let mut map = serializer.serialize_map(None)?;
        map.serialize_entry("name", self.name())?;
        if let Self::BuiltinExtension { source, body, .. } = self {
            map.serialize_entry("source", &Extension { source, body })?;
        }
        if let Some(occurrence) = self.occurrence() {
            map.serialize_entry("occurrence", occurrence)?;
        }
        map.end()
    }
}

impl<'de> Deserialize<'de> for CapturedSkill {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        use serde::de::Error;
        #[derive(Deserialize)]
        struct Binding {
            name: String,
            occurrence: Option<Box<OccurrenceSettings>>,
            source: Option<Extension<SkillOrigin, String>>,
        }

        let value = serde_json::Value::deserialize(deserializer)?;
        if value.get("content").is_some() {
            return serde_json::from_value(value)
                .map(Self::Frozen)
                .map_err(D::Error::custom);
        }
        let Binding {
            name,
            occurrence,
            source,
        } = serde_json::from_value(value).map_err(D::Error::custom)?;
        Ok(match source {
            Some(Extension { source, body }) => Self::BuiltinExtension {
                name,
                occurrence,
                source,
                body,
            },
            None => Self::Builtin { name, occurrence },
        })
    }
}
