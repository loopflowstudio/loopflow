//! The three shapes persisted in a Run's Graph. Only frozen definitions store
//! the full prompt. The other two follow the installed builtin at launch.
use serde::{Deserialize, Deserializer, Serialize};

use super::{OccurrenceSettings, Skill, SkillOrigin};

// The addendum lives under source.body in existing Run and Task Graph JSON.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SkillAddendum {
    #[serde(flatten)]
    pub origin: SkillOrigin,
    pub body: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(untagged)]
pub enum CapturedSkill {
    Builtin {
        name: String,
        #[serde(skip_serializing_if = "Option::is_none")]
        occurrence: Option<Box<OccurrenceSettings>>,
    },
    BuiltinExtension {
        name: String,
        source: SkillAddendum,
        #[serde(skip_serializing_if = "Option::is_none")]
        occurrence: Option<Box<OccurrenceSettings>>,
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

impl<'de> Deserialize<'de> for CapturedSkill {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        use serde::de::Error;
        #[derive(Deserialize)]
        struct Binding {
            name: String,
            occurrence: Option<Box<OccurrenceSettings>>,
            source: Option<SkillAddendum>,
        }

        // A malformed frozen Skill or addendum must never fall back to a bare builtin.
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
            Some(source) => Self::BuiltinExtension {
                name,
                occurrence,
                source,
            },
            None => Self::Builtin { name, occurrence },
        })
    }
}
