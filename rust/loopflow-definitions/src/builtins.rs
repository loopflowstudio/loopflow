//! Built-in skill definitions and system docs embedded in the binary.
//!
//! Registration is automatic: drop a file into the right builtins/
//! subdirectory and build.rs generates the HashMap entries.

use crate::name::portable_name;

/// Launcher guidance every launch carries: driving lf, Tasks, delegation and notes.
pub const LOOPFLOW_DOC: &str = include_str!("builtins/LOOPFLOW.md");

/// How a standalone chat can become managed Work.
pub const LOOPFLOW_OUTSIDE_GIT: &str = include_str!("builtins/LOOPFLOW_OUTSIDE_GIT.md");

/// Default engineering principles and voice; repositories and homes may replace or extend it via SOUL.md.
pub const SOUL_DOC: &str = include_str!("builtins/SOUL.md");

/// What a headless launch is told: nobody is in the conversation.
pub const MODE_HEADLESS: &str = include_str!("builtins/modes/headless.md");

/// What an interactive launch is told: someone is in the conversation.
pub const MODE_INTERACTIVE: &str = include_str!("builtins/modes/interactive.md");

/// Review page kit: shared interactive runtime, base stylesheet, default theme,
/// and built-in `<lf-component>` templates.
pub const PAGE_RUNTIME_JS: &str = include_str!("builtins/page/runtime.js");
pub const PAGE_BASE_CSS: &str = include_str!("builtins/page/base.css");
pub const PAGE_DEFAULT_THEME_CSS: &str = include_str!("builtins/page/theme.css");

/// Built-in `<lf-component>` template HTML (and optional stylesheet) by name.
pub fn get_builtin_page_component(name: &str) -> Option<(&'static str, Option<&'static str>)> {
    match name {
        "decision" => Some((
            include_str!("builtins/page/components/decision/template.html"),
            None,
        )),
        "before-after" => Some((
            include_str!("builtins/page/components/before-after/template.html"),
            None,
        )),
        _ => None,
    }
}

/// Returns the content of a built-in skill, if it exists.
pub fn get_builtin_skill(name: &str) -> Option<&'static str> {
    BUILTIN_SKILLS.get(portable_name(name).as_str()).copied()
}

/// One-line description for a built-in skill. Prefers the `description:` frontmatter
/// field, falling back to the first prose line after the closing `---`.
/// Returns an empty string if neither is present.
pub fn builtin_skill_description(name: &str) -> String {
    let Some(content) = get_builtin_skill(name) else {
        return String::new();
    };
    crate::text::skill_description(content).unwrap_or_default()
}

/// Returns the content of a built-in graph, if it exists.
pub fn get_builtin_graph(name: &str) -> Option<&'static str> {
    BUILTIN_GRAPHS.get(portable_name(name).as_str()).copied()
}

/// Resolve a builtin skill key: exact name, `operate` for `repo-operate`, then
/// a unique namespace suffix. Returns `None` for absent or ambiguous names.
pub fn resolve_builtin_skill(name: &str) -> Option<&'static str> {
    if let Some((key, _)) = BUILTIN_SKILLS.get_key_value(portable_name(name).as_str()) {
        return Some(key);
    }
    // Repository operation owns the short name; Wave operation stays explicit.
    if name == "operate" {
        return BUILTIN_SKILLS
            .get_key_value("repo-operate")
            .map(|(key, _)| *key);
    }
    resolve_shortcut(name, BUILTIN_SKILLS_SHORTCUTS)
}

/// Resolve a canonical or slash spelling, then a unique source-namespace shortcut.
/// Hyphen suffixes do not create shortcuts. Absent or ambiguous names return `None`.
pub fn resolve_builtin_graph(name: &str) -> Option<&'static str> {
    if let Some((key, _)) = BUILTIN_GRAPHS.get_key_value(portable_name(name).as_str()) {
        return Some(key);
    }
    resolve_shortcut(name, BUILTIN_GRAPHS_SHORTCUTS)
}

fn resolve_shortcut(name: &str, shortcuts: &[(&str, &'static str)]) -> Option<&'static str> {
    shortcuts
        .iter()
        .find(|(bare, _)| *bare == name)
        .map(|(_, key)| *key)
}

/// List of all built-in skill names.
pub fn builtin_skill_names() -> Vec<&'static str> {
    BUILTIN_SKILLS.keys().copied().collect()
}

/// List of all built-in graph names.
pub fn builtin_graph_names() -> Vec<&'static str> {
    BUILTIN_GRAPHS.keys().copied().collect()
}

/// The category a builtin Graph is filed under: `Task` or `Wave`.
pub fn builtin_graph_category(name: &str) -> Option<&'static str> {
    let name = resolve_builtin_graph(name)?;
    BUILTIN_GRAPH_CATEGORIES
        .iter()
        .find(|(_, names)| names.contains(&name))
        .map(|(category, _)| *category)
}

/// One embedded top-level user documentation page from `docs/*.md`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BuiltinDoc {
    pub slug: &'static str,
    pub title: &'static str,
    pub content: &'static str,
}

/// All embedded user documentation pages, sorted by topic slug.
pub fn builtin_docs() -> &'static [BuiltinDoc] {
    BUILTIN_DOCS
}

/// Look up an embedded user doc by slug (case-insensitive, optional `.md` suffix).
pub fn get_builtin_doc(topic: &str) -> Option<&'static BuiltinDoc> {
    let normalized = topic.trim().to_ascii_lowercase();
    let slug = normalized.strip_suffix(".md").unwrap_or(&normalized);
    BUILTIN_DOCS.iter().find(|doc| doc.slug == slug)
}

// Generated by build.rs — scans builtins/ subdirectories and docs/*.md automatically.
include!(concat!(env!("OUT_DIR"), "/builtin_skills.rs"));
include!(concat!(env!("OUT_DIR"), "/builtin_graphs.rs"));
include!(concat!(env!("OUT_DIR"), "/builtin_graph_categories.rs"));
include!(concat!(env!("OUT_DIR"), "/builtin_skill_categories.rs"));
include!(concat!(env!("OUT_DIR"), "/builtin_docs.rs"));

#[cfg(test)]
mod tests {
    use super::{
        builtin_skill_description, builtin_skill_names, get_builtin_graph, get_builtin_skill,
        resolve_builtin_skill, BUILTIN_SKILLS, LOOPFLOW_DOC, PAGE_BASE_CSS,
    };

    #[test]
    fn builtin_page_css_braces_balance() {
        let mut css = PAGE_BASE_CSS.to_string();
        while let Some(start) = css.find("/*") {
            let end = css[start..].find("*/").expect("comment closes") + start + 2;
            css.replace_range(start..end, "");
        }
        let mut depth = 0i32;
        for (line, text) in css.lines().enumerate() {
            for c in text.chars() {
                match c {
                    '{' => depth += 1,
                    '}' => depth -= 1,
                    _ => {}
                }
                assert!(depth >= 0, "unmatched `}}` at base.css line {}", line + 1);
            }
        }
        assert_eq!(depth, 0, "base.css leaves {depth} blocks open");
    }

    #[test]
    fn loop_deciders_share_one_blocked_rule() {
        let rule = |name| {
            get_builtin_skill(name)
                .unwrap()
                .lines()
                .find(|line| line.starts_with("- **`blocked`:**"))
                .expect("loop decision needs a blocked rule")
        };
        let blocked = rule("concept-review");
        assert_eq!(blocked, rule("realign"));
        assert!(blocked.contains("## Deferred findings"));
        assert!(!blocked.contains("legacy"));
    }

    #[test]
    fn kickoff_and_concept_review_share_the_noun_inventory() {
        let kickoff = get_builtin_skill("kickoff").unwrap();
        let review = get_builtin_skill("concept-review").unwrap();
        assert!(kickoff.contains("## Noun inventory"));
        assert!(review.contains("## Noun inventory"));
        assert!(!review.contains("flag it for a person"));
    }

    /// Builtins run in repositories without this one's files; `docs:` belongs
    /// to repository skills.
    #[test]
    fn builtin_skills_include_no_repository_docs() {
        for name in builtin_skill_names() {
            let source = get_builtin_skill(name).expect("listed builtin");
            let frontmatter = crate::text::split_frontmatter(source)
                .map(|(frontmatter, _)| frontmatter)
                .unwrap_or_default();
            assert!(
                !frontmatter.lines().any(|line| line.starts_with("docs:")),
                "builtin {name} declares docs"
            );
        }
    }

    #[test]
    fn retired_ingest_skill_is_not_registered() {
        assert!(get_builtin_skill("ingest").is_none());
    }

    #[test]
    fn builtin_skills_carry_no_interactive_scheduling_metadata() {
        for (name, skill) in BUILTIN_SKILLS.iter() {
            assert!(
                !skill.lines().any(|line| line.starts_with("interactive:")),
                "{name} still carries retired interactive scheduling metadata"
            );
        }
        assert!(get_builtin_skill("code-review").is_none());
    }

    #[test]
    fn execution_context_grants_delegation_by_tier() {
        assert!(!LOOPFLOW_DOC.contains("lf screenshot"));
        assert!(!LOOPFLOW_DOC.contains("lf pm show"));
        assert!(!LOOPFLOW_DOC.contains("--detach"));

        let wave = get_builtin_skill("wave/operate").expect("wave operate");
        assert!(!wave.contains("lf loop"));

        let task = get_builtin_skill("implement").expect("implementation");
        assert!(!task.contains("lf pm task done"));

        assert!(get_builtin_graph("task").is_none());
        let first = get_builtin_graph("task-design").expect("Task first graph");
        assert!(first.contains("- kickoff"));
        // Breakpoints belong to the Task graphs; the Graphs they compose run on their own.
        for graph in ["task-design", "pursue", "incident"] {
            let content = get_builtin_graph(graph).unwrap_or_else(|| panic!("{graph} is builtin"));
            assert!(!content.contains("interactive:") && !content.contains("- breakpoint"));
        }
        assert!(get_builtin_graph("build")
            .expect("Task loop graph")
            .contains("cmd: sync"));
        assert!(get_builtin_graph("deliver")
            .expect("Task final graph")
            .contains("- cmd: land"));
        assert!(get_builtin_graph("finish-delivery").is_none());
        assert!(get_builtin_skill("follow-through").is_none());

        for wrapper in ["design", "launch-plan", "ship-5whys", "wave"] {
            assert!(get_builtin_graph(wrapper).is_none());
        }
    }

    #[test]
    fn builtin_skills_do_not_name_retired_commands() {
        let retired = [
            "lf docs",
            "lf list",
            "lf work tree",
            "lf session card",
            "lf session ready",
            "lf session complete",
            "lf handoff",
            "lf reviews",
            "lf pr ",
            "lf arm",
            "--wait-and-fix",
            "lf task receipt",
            "lf task acknowledge",
            "lf task decide",
            "lf task request-decision",
            "lf task review",
            "lf project follow-up",
            "lf project receipt",
            "lf project acknowledge",
            "lf project decide",
            "lf project request-decision",
        ];

        for (name, skill) in BUILTIN_SKILLS.iter() {
            for command in retired {
                assert!(
                    !skill.contains(command),
                    "{name} still instructs agents to run retired `{command}`"
                );
            }
        }
    }

    #[test]
    fn consolidated_catalog_removes_variants_without_aliases() {
        for name in [
            "restore",
            "expand",
            "integrate-upstream",
            "ship-5whys",
            "task/clarify",
            "task/pursue",
            "task/mutate",
            "iterate",
            "scan",
            "assess",
            "mutate",
            "review",
            "vsm/operate",
            "s2-scan",
            "s2-assess",
            "s3-scan",
            "s3-assess",
            "s4-scan",
            "s4-assess",
            "s5-scan",
            "s5-assess",
            "review-design",
            "pr-review",
            "arch-map",
            "arch-review",
            "surface-map",
            "surface-review",
            "tech-map",
        ] {
            assert!(get_builtin_skill(name).is_none(), "{name}");
        }
        for name in [
            "slice",
            "pair",
            "design-and-ship",
            "sync",
            "launch-plan",
            "garden",
            "garden-act",
            "build-or-silent",
            "s1-build",
            "govern-operations",
            "govern-control",
            "govern-coordination",
            "govern-intelligence",
            "govern-identity",
            "arch-review",
            "surface-review",
            "tech-review",
        ] {
            assert!(get_builtin_graph(name).is_none(), "{name}");
        }
        for name in [
            "design",
            "kickoff",
            "debug",
            "s1",
            "s2",
            "s3",
            "s4",
            "s5",
            "reduce",
            "polish",
            "concept-review",
            "security-review",
            "ship-review",
            "explore",
            "research",
            "qa",
            "triage",
            "demo",
            "measure",
            "optimize-plan",
            "tour",
        ] {
            assert!(get_builtin_skill(name).is_some(), "{name}");
        }
    }

    #[test]
    fn optimize_is_a_subroutine_that_leaves_delivery_to_its_caller() {
        let graph = get_builtin_graph("optimize").expect("optimize graph");
        let steps: Vec<_> = graph.lines().filter(|l| !l.starts_with('#')).collect();
        for delivery in ["deliver", "review-and-publish", "land", "interactive:"] {
            assert!(!steps.iter().any(|s| s.contains(delivery)), "{delivery}");
        }
    }

    #[test]
    fn ship_review_fixes_or_iterates_instead_of_asking_to_fix() {
        let skill = get_builtin_skill("ship-review").expect("ship-review skill");

        for contract in ["lf publish", "tour.yaml", "## Review targets", "`iterate`"] {
            assert!(skill.contains(contract), "ship-review omits {contract:?}");
        }
        let offered = skill
            .lines()
            .find(|line| line.contains("recommendation=\""))
            .expect("decision card guidance");
        assert!(offered.contains("File Task") && offered.contains("Drop"));
        assert!(!offered.contains("Fix here"));
    }

    #[test]
    fn release_notes_names_its_standalone_contract() {
        let skill = get_builtin_skill("release-notes").expect("release-notes skill");

        let mut range = skill;
        for target in [
            "supplied commit",
            "published final tag",
            "newest `vX.Y.Z-rc.N`",
            "in numeric order",
            "default branch tip",
        ] {
            let (_, rest) = range
                .split_once(target)
                .unwrap_or_else(|| panic!("release-notes omits or misorders {target:?}"));
            range = rest;
        }

        for contract in [
            "git log --first-parent",
            "gh pr list",
            "gh pr view",
            "lf task list --closed --json",
            "lf work show <ID> --json",
            "release/vX.Y.Z/NOTES.md",
            "`release/unreleased/` at the target commit",
            "Operational notes",
            "Delete the files you folded in",
            "later history or local edits",
        ] {
            assert!(skill.contains(contract), "release-notes omits {contract:?}");
        }

        assert!(!skill.contains("LF_RELEASE_NOTES_"));
    }

    #[test]
    fn release_run_follows_the_repository_workflow() {
        let skill = get_builtin_skill("release-run").expect("release-run skill");

        for contract in [
            ".github/workflows/release*.yml",
            "stop before dispatching",
            "planned commit",
            "lf worktree create",
            "lf release-notes VERSION SHA",
            "source-commit input",
            "release/README.md",
            "inbox deletions",
            "env -u LF_AS lf land",
            "landed commit",
            "gh release edit TAG --notes-file release/TAG/NOTES.md",
            "gh workflow run",
            "gh run list",
            "gh run watch ID --exit-status",
        ] {
            assert!(skill.contains(contract), "release-run omits {contract:?}");
        }

        for repo_specific in ["candidate=", "promote=", "final=", "ref="] {
            assert!(!skill.contains(repo_specific), "{repo_specific}");
        }
    }

    #[test]
    fn generic_execution_skills_never_infer_a_wave_or_require_pm() {
        for name in ["implement", "research", "sync-conflicts"] {
            let skill = get_builtin_skill(name).expect("generic skill");
            assert!(!skill.contains("matches this work"), "{name}");
            assert!(!skill.contains("lf pm show"), "{name}");
        }
    }

    #[test]
    fn capture_tasks_is_discoverable_without_aliases() {
        assert!(get_builtin_skill("capture-tasks").is_some());
        assert!(!builtin_skill_description("capture-tasks").is_empty());
        assert_eq!(
            resolve_builtin_skill("capture-tasks"),
            Some("capture-tasks")
        );
        assert!(get_builtin_skill("design").is_some());
        for name in ["capture-task", "create-task"] {
            assert!(get_builtin_skill(name).is_none());
        }
    }

    #[test]
    fn retired_skills_are_not_registered() {
        for name in [
            "export-memory",
            "update-wave",
            "record-learnings",
            "wave-report",
            "testing-audit",
            "verify",
        ] {
            assert!(get_builtin_skill(name).is_none(), "{name}");
        }
    }

    #[test]
    fn embedded_user_docs_are_sorted_and_exclude_dev_pages() {
        let docs = super::builtin_docs();
        assert!(!docs.is_empty());
        assert!(docs.windows(2).all(|pair| pair[0].slug < pair[1].slug));
        for slug in ["agent-api", "work", "sessions", "ops", "config"] {
            let doc = super::get_builtin_doc(slug).unwrap_or_else(|| panic!("missing doc {slug}"));
            assert!(!doc.title.is_empty(), "{slug} title");
            assert!(doc.content.contains("# "), "{slug} content");
            assert_eq!(super::get_builtin_doc(&format!("{slug}.md")), Some(doc));
        }
        assert!(super::get_builtin_doc("reference").is_none());
        assert!(super::get_builtin_doc("missing-topic").is_none());
    }

    #[test]
    fn builtin_skills_omit_identity_framing_and_the_user() {
        for (name, content) in BUILTIN_SKILLS.iter() {
            for (index, line) in content.lines().enumerate() {
                let trimmed = line.trim();
                assert!(
                    !trimmed.starts_with("You are a ")
                        && !trimmed.starts_with("This prompt helps with"),
                    "builtin skill `{name}` line {} uses identity/preamble framing: {trimmed}",
                    index + 1
                );
                let lower = trimmed.to_ascii_lowercase();
                if let Some(pos) = lower.find("the user") {
                    let tail = &lower[pos..];
                    let allowed = tail.starts_with("the user docs")
                        || tail.starts_with("the user guide")
                        || tail.starts_with("the user-facing");
                    assert!(
                        allowed,
                        "builtin skill `{name}` line {} refers to 'the user': {trimmed}",
                        index + 1
                    );
                }
            }
        }
    }
}
