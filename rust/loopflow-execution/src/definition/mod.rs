pub use loopflow_definitions::name;

use std::path::Path;

use crate::error::LoadError;
use crate::graph::DefinitionLoader;
use crate::graph::GraphDefinition;
use crate::graph::Skill;
use serde::{Deserialize, Serialize};

/// Kind restriction for named-definition lookup; commands are selected by the CLI tree.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DefinitionKind {
    Skill,
    Graph,
}

impl DefinitionKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Skill => "skill",
            Self::Graph => "graph",
        }
    }
}

/// A named definition selected for direct execution.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Target {
    Skill(Skill),
    Graph(GraphDefinition),
}

/// Resolve local definitions. Only absence permits falling back to a skill.
pub fn resolve_definition(
    repo: &Path,
    name: &str,
    kind: Option<DefinitionKind>,
) -> Result<Target, LoadError> {
    let catalog = crate::skills::catalog::SkillCatalog::discover(Some(repo))?;
    DefinitionLoader::new(Some(repo), &catalog).resolve(name, kind)
}

#[cfg(test)]
mod tests {
    use super::{resolve_definition, Target};
    use std::fs;
    use tempfile::TempDir;

    #[test]
    fn operate_resolves_to_repo_and_wave_operate_stays_explicit() {
        let tmp = TempDir::new().unwrap();
        for (name, expected) in [
            ("operate", "repo-operate"),
            ("repo/operate", "repo-operate"),
            ("wave/operate", "wave-operate"),
        ] {
            let Target::Skill(skill) = resolve_definition(tmp.path(), name, None).unwrap() else {
                panic!("expected a skill for {name}");
            };
            assert_eq!(skill.name, expected);
        }

        let skills = tmp.path().join(".lf/skills/repo");
        fs::create_dir_all(&skills).unwrap();
        fs::write(skills.join("operate.md"), "Repository operation override").unwrap();
        let Target::Skill(hierarchical) =
            resolve_definition(tmp.path(), "repo/operate", None).unwrap()
        else {
            panic!("expected hierarchical skill");
        };
        assert_eq!(hierarchical.name, "repo/operate");
        assert_eq!(hierarchical.content, "Repository operation override");
        let Target::Skill(shortcut) = resolve_definition(tmp.path(), "operate", None).unwrap()
        else {
            panic!("expected builtin shortcut");
        };
        assert_eq!(shortcut.name, "repo-operate");
        assert!(shortcut.source.is_none());

        fs::write(
            tmp.path().join(".lf/skills/repo-operate.md"),
            "Literal dashed override",
        )
        .unwrap();
        let Target::Skill(shortcut) = resolve_definition(tmp.path(), "operate", None).unwrap()
        else {
            panic!("expected override of the shortcut's exact builtin name");
        };
        assert_eq!(shortcut.name, "repo-operate");
        assert_eq!(shortcut.content, "Literal dashed override");
    }

    #[test]
    fn untyped_names_resolve_available_definitions() {
        let tmp = TempDir::new().expect("tempdir");
        for name in ["design", "launch-plan", "debug", "unbreak", "implement"] {
            assert!(
                matches!(
                    resolve_definition(tmp.path(), name, None).unwrap(),
                    Target::Skill(_)
                ),
                "{name}"
            );
        }
        // A Task's workflow is a graph like any other.
        for name in ["pursue", "incident", "vsm-operate", "feature", "code"] {
            assert!(
                matches!(
                    resolve_definition(tmp.path(), name, None).unwrap(),
                    Target::Graph(_)
                ),
                "{name}"
            );
        }
    }
}
