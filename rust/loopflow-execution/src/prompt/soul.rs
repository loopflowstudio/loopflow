//! Resolve engineering principles and voice (`SOUL.md`) across builtin, home, and repo layers.

use std::fs;
use std::path::{Path, PathBuf};

use crate::trace::ContextScope;

/// Resolved `SOUL.md` content and provenance for one prompt assembly.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResolvedSoul {
    pub content: String,
    pub label: String,
    pub source_path: Option<PathBuf>,
    pub scope: ContextScope,
}

/// Resolve `SOUL.md` from builtin default -> `$LF_HOME/SOUL.md` -> `<repo>/SOUL.md` (or `.lf/SOUL.md`).
///
/// An override file with YAML frontmatter `extends: builtin` or `extends: parent` appends its body
/// to the previous layer; plain Markdown replaces it. An empty file opts out cleanly (`None`).
pub fn resolve_soul(repo_root: &Path) -> Option<ResolvedSoul> {
    resolve_soul_with_home(repo_root, &crate::store::lf_home_dir())
}

pub(crate) fn resolve_soul_with_home(repo_root: &Path, lf_home: &Path) -> Option<ResolvedSoul> {
    let mut current = loopflow_definitions::builtins::SOUL_DOC.trim().to_string();
    let mut label = "SOUL.md".to_string();
    let mut source_path: Option<PathBuf> = None;
    let mut scope = ContextScope::Global;

    let mut layers: Vec<(PathBuf, ContextScope, String)> = Vec::new();
    let home_soul = lf_home.join("SOUL.md");
    if home_soul.is_file() {
        layers.push((home_soul, ContextScope::Global, "SOUL.md".to_string()));
    }
    if !repo_root.as_os_str().is_empty() {
        let root_soul = repo_root.join("SOUL.md");
        let lf_soul = repo_root.join(".lf/SOUL.md");
        if root_soul.is_file() {
            layers.push((root_soul, ContextScope::Repo, "SOUL.md".to_string()));
        } else if lf_soul.is_file() {
            layers.push((lf_soul, ContextScope::Repo, ".lf/SOUL.md".to_string()));
        }
    }

    for (path, layer_scope, layer_label) in layers {
        let Ok(raw) = fs::read_to_string(&path) else {
            continue;
        };
        let (extends, body) = parse_soul_layer(&raw);
        if extends {
            if !body.is_empty() {
                if current.is_empty() {
                    current = body;
                } else {
                    current = format!("{current}\n\n{body}");
                }
            }
        } else {
            current = body;
        }
        source_path = Some(path);
        scope = layer_scope;
        label = layer_label;
    }

    let trimmed = current.trim();
    if trimmed.is_empty() {
        return None;
    }
    Some(ResolvedSoul {
        content: trimmed.to_string(),
        label,
        source_path,
        scope,
    })
}

/// Format `<lf:soul>` for system prompt assembly when resolved content is non-empty.
pub fn soul_section(repo_root: &Path) -> Option<(ResolvedSoul, String)> {
    let soul = resolve_soul(repo_root)?;
    let section = format!("<lf:soul>\n{}\n</lf:soul>", soul.content);
    Some((soul, section))
}

fn parse_soul_layer(raw: &str) -> (bool, String) {
    let Some((frontmatter, body)) = loopflow_definitions::text::split_frontmatter(raw) else {
        return (false, raw.trim().to_string());
    };
    let extends = serde_yaml_ng::from_str::<serde_yaml_ng::Value>(frontmatter)
        .ok()
        .and_then(|val| val.get("extends").cloned())
        .is_some_and(|val| match val {
            serde_yaml_ng::Value::Bool(flag) => flag,
            serde_yaml_ng::Value::String(s) => matches!(s.trim(), "builtin" | "parent"),
            _ => false,
        });
    (extends, body.trim().to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_to_builtin_soul_when_no_override_exists() {
        let home = tempfile::tempdir().unwrap();
        let repo = tempfile::tempdir().unwrap();
        let resolved = resolve_soul_with_home(repo.path(), home.path()).unwrap();
        assert_eq!(
            resolved.content,
            loopflow_definitions::builtins::SOUL_DOC.trim()
        );
        assert_eq!(resolved.scope, ContextScope::Global);
        assert!(resolved.source_path.is_none());
    }

    #[test]
    fn repo_soul_replaces_builtin_by_default() {
        let home = tempfile::tempdir().unwrap();
        let repo = tempfile::tempdir().unwrap();
        fs::write(
            repo.path().join("SOUL.md"),
            "# Custom\n\nShip small diffs.\n",
        )
        .unwrap();
        let resolved = resolve_soul_with_home(repo.path(), home.path()).unwrap();
        assert_eq!(resolved.content, "# Custom\n\nShip small diffs.");
        assert_eq!(resolved.scope, ContextScope::Repo);
        assert_eq!(resolved.label, "SOUL.md");
    }

    #[test]
    fn repo_soul_can_extend_builtin_and_home_layer() {
        let home = tempfile::tempdir().unwrap();
        let repo = tempfile::tempdir().unwrap();
        fs::write(
            home.path().join("SOUL.md"),
            "---\nextends: builtin\n---\nPersonal rule.\n",
        )
        .unwrap();
        fs::create_dir_all(repo.path().join(".lf")).unwrap();
        fs::write(
            repo.path().join(".lf/SOUL.md"),
            "---\nextends: parent\n---\nRepo rule.\n",
        )
        .unwrap();
        let resolved = resolve_soul_with_home(repo.path(), home.path()).unwrap();
        assert!(resolved
            .content
            .starts_with(loopflow_definitions::builtins::SOUL_DOC.trim()));
        assert!(resolved.content.contains("Personal rule."));
        assert!(resolved.content.ends_with("Repo rule."));
        assert_eq!(resolved.label, ".lf/SOUL.md");
    }

    #[test]
    fn empty_repo_soul_opts_out_cleanly() {
        let home = tempfile::tempdir().unwrap();
        let repo = tempfile::tempdir().unwrap();
        fs::write(repo.path().join("SOUL.md"), "   \n").unwrap();
        assert!(resolve_soul_with_home(repo.path(), home.path()).is_none());
    }
}
