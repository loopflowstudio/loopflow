//! Setting keys sit on their primitive: `repo.tracker.linear.team`,
//! `skill.<name>.agent`, `wave.graph`, `wave.<id>.account`. The typed catalogue
//! (`Config`) keeps the released layout (`planning: {provider}`, `skills`,
//! `graph`, `waves`), which is also each key's shorthand. Readers accept every
//! spelling (including the released `repo.plan`, `plan` and `linear.team`) and
//! fold a document into the typed layout; writers gather the key's group into
//! that released layout, the one both builds read, before they edit it.
use serde_yaml_ng::{Mapping, Value};

pub(super) const CONTEXT_ALIASES: &[(&str, &str)] = &[
    ("docs", "docs"),
    ("exclude", "exclude"),
    ("diff", "diff"),
    ("diff_files", "diff_files"),
    ("paste", "paste"),
    ("context_budgets", "budgets"),
];

/// A Wave's own file already stands on the primitive: `graph` stays bare there.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Root {
    General,
    Wave,
}

/// Components inside the externally tagged tracker setting.
pub fn tracker_path<'a, 'b>(parts: &'a [&'b str]) -> Option<&'a [&'b str]> {
    match parts {
        ["repo", "tracker", rest @ ..] | ["tracker", rest @ ..] => Some(rest),
        ["linear", "team"] => Some(parts),
        _ => None,
    }
}

// Released shape until LOO-784 writes canonical spellings.
fn released_tracker(value: Value) -> Option<Value> {
    let (tag, mut fields) = match value {
        Value::String(tag) => (Value::String(tag), Mapping::new()),
        Value::Mapping(map) if map.len() == 1 => {
            let (tag, fields) = map.into_iter().next()?;
            (tag, fields.as_mapping()?.clone())
        }
        _ => return None,
    };
    if fields.insert("provider".into(), tag).is_some() {
        return None;
    }
    Some(Value::Mapping(fields))
}

pub(crate) fn tracker_value(document: &Value) -> Value {
    let Some(mut fields) = document
        .get("planning")
        .and_then(Value::as_mapping)
        .cloned()
    else {
        return Value::Null;
    };
    let Some(tag) = fields.remove("provider") else {
        return Value::Null;
    };
    Value::Mapping([(tag, Value::Mapping(fields))].into_iter().collect())
}

/// Edit a tracker declaration in the folded document. Selecting another
/// tracker replaces the previous tracker's settings as one value.
pub fn edit_tracker(
    document: &mut Value,
    fields: &[&str],
    value: Option<Value>,
) -> anyhow::Result<()> {
    use super::{files, settings};
    let remove = value.is_none();
    let mut tracker = tracker_value(document);
    if let Some(value) = value {
        if fields
            .first()
            .is_some_and(|tag| tracker.get(*tag).is_none())
        {
            tracker = Value::Null;
        }
        settings::insert(&mut tracker, fields, value);
    } else if fields.is_empty() || (fields.len() == 1 && tracker.get(fields[0]).is_some()) {
        tracker = Value::Null;
    } else if let Some((tag, rest)) = fields.split_first() {
        if let Some(options) = tracker.get_mut(*tag) {
            files::remove(options, rest);
        }
    }
    if tracker.is_null() && remove {
        files::remove(document, &["planning"]);
    } else {
        let released = released_tracker(tracker)
            .ok_or_else(|| anyhow::anyhow!("name one tracker and its settings"))?;
        settings::validate_value(&["planning"], &released)?;
        settings::insert(document, &["planning"], released);
    }
    Ok(())
}

fn owned(parts: &[&str]) -> Vec<String> {
    parts.iter().copied().map(str::to_owned).collect()
}

/// The typed path any spelling of a key names.
pub fn typed(parts: &[&str]) -> Vec<String> {
    if let Some(path) = tracker_path(parts) {
        return [
            vec!["planning".into()],
            owned(path.get(1..).unwrap_or_default()),
        ]
        .concat();
    }
    match parts {
        ["repo", "plan", rest @ ..] | ["plan", rest @ ..] => {
            [vec!["planning".into()], owned(rest)].concat()
        }
        ["skill", name, rest @ ..] => [vec!["skills".into(), (*name).into()], owned(rest)].concat(),
        [super::REPOSITORIES_ALIAS, rest @ ..] => {
            [vec!["repositories".into()], owned(rest)].concat()
        }
        ["wave", "graph"] => vec!["graph".into()],
        ["wave" | "waves", id, rest @ ..] => {
            [vec!["waves".into(), (*id).into()], typed(rest)].concat()
        }
        _ => owned(parts),
    }
}

pub fn typed_key(key: &str) -> String {
    typed(&key.split('.').collect::<Vec<_>>()).join(".")
}

/// The canonical spelling of a typed path.
pub fn canonical(parts: &[&str], root: Root) -> Vec<String> {
    match parts {
        ["planning"] => vec!["repo".into(), "tracker".into()],
        ["skills", name, rest @ ..] => [vec!["skill".into(), (*name).into()], owned(rest)].concat(),
        ["graph"] if root == Root::General => vec!["wave".into(), "graph".into()],
        ["waves", id, rest @ ..] => [
            vec!["wave".into(), (*id).into()],
            canonical(rest, Root::Wave),
        ]
        .concat(),
        _ => owned(parts),
    }
}

pub fn canonical_key(key: &str) -> String {
    canonical(&key.split('.').collect::<Vec<_>>(), Root::General).join(".")
}

/// Every spelling of a typed path, canonical first, as a document may hold it.
pub fn spellings(parts: &[&str], root: Root) -> Vec<Vec<String>> {
    let group = |heads: Vec<Vec<String>>, rest: &[&str]| -> Vec<Vec<String>> {
        heads
            .into_iter()
            .map(|head| [head, owned(rest)].concat())
            .collect()
    };
    match parts {
        ["context", name] => {
            let mut paths = vec![owned(parts)];
            if let Some((old, _)) = CONTEXT_ALIASES.iter().find(|(_, new)| new == name) {
                paths.push(owned(&[old]));
            }
            paths
        }
        ["planning", "team"] => vec![
            vec!["repo".into(), "plan".into(), "team".into()],
            vec!["plan".into(), "team".into()],
            vec!["planning".into(), "team".into()],
            vec!["linear".into(), "team".into()],
        ],
        ["planning"] => [
            "repo.tracker",
            "tracker",
            "repo.plan",
            "plan",
            "planning",
            "linear.team",
        ]
        .map(|path| path.split('.').map(str::to_owned).collect())
        .to_vec(),
        ["planning", rest @ ..] => group(
            vec![
                vec!["repo".into(), "plan".into()],
                vec!["plan".into()],
                vec!["planning".into()],
            ],
            rest,
        ),
        ["skills", name, rest @ ..] => group(
            vec![
                vec!["skill".into(), (*name).into()],
                vec!["skills".into(), (*name).into()],
            ],
            rest,
        ),
        ["repositories", rest @ ..] => group(
            vec![
                vec!["repositories".into()],
                vec![super::REPOSITORIES_ALIAS.into()],
            ],
            rest,
        ),
        ["graph"] if root == Root::General => {
            vec![
                vec!["wave".into(), "graph".into()],
                vec!["graph".into()],
                vec![super::GRAPH_ALIAS.into()],
            ]
        }
        ["graph"] => vec![owned(parts), vec![super::GRAPH_ALIAS.into()]],
        ["waves", id, rest @ ..] => {
            let tails = spellings(rest, Root::Wave);
            ["wave", "waves"]
                .iter()
                .flat_map(|head| {
                    tails.iter().map(move |tail| {
                        [vec![(*head).into(), (*id).into()], tail.clone()].concat()
                    })
                })
                .collect()
        }
        _ => vec![owned(parts)],
    }
}

/// Fold every spelling in `document` into the typed layout; a canonical
/// spelling wins over a shorthand of the same key.
pub fn fold(document: &mut Value) {
    let Some(map) = document.as_mapping_mut() else {
        return;
    };
    // `repo:` also keys a settings recovery file by repository path; only its
    // tracker settings belong to configuration.
    let repo_plan = map
        .get_mut("repo")
        .and_then(Value::as_mapping_mut)
        .and_then(|repo| repo.remove("plan"));
    let repo_tracker = map
        .get_mut("repo")
        .and_then(Value::as_mapping_mut)
        .and_then(|repo| repo.remove("tracker"));
    if map
        .get("repo")
        .is_some_and(|repo| repo.as_mapping().is_some_and(Mapping::is_empty))
    {
        map.remove("repo");
    }
    // The canonical spelling goes last, so it wins over its shorthand.
    if let Some(plan) = map.remove("plan") {
        merge(map, "planning".into(), plan);
    }
    if let Some(plan) = repo_plan {
        merge(map, "planning".into(), plan);
    }
    // The released `linear: {team}` block.
    if let Some(team) = map
        .get_mut("linear")
        .and_then(Value::as_mapping_mut)
        .and_then(|linear| linear.remove("team"))
    {
        if let Some(planning) = map.get_mut("planning").and_then(Value::as_mapping_mut) {
            if planning.get("provider").and_then(Value::as_str) == Some("linear")
                && !planning.contains_key("team")
            {
                planning.insert("team".into(), team);
            }
        }
    }
    if map
        .get("linear")
        .is_some_and(|linear| linear.as_mapping().is_some_and(Mapping::is_empty))
    {
        map.remove("linear");
    }
    let shorthand = map.remove("tracker");
    if let Some(tracker) = repo_tracker.or(shorthand) {
        // A malformed tracker must reach config validation as an invalid value.
        let planning = released_tracker(tracker.clone())
            .unwrap_or_else(|| Value::Mapping([("tracker".into(), tracker)].into_iter().collect()));
        map.insert("planning".into(), planning);
    }
    if let Some(skill) = map.remove("skill") {
        let mut merged = map.remove("skills").unwrap_or(Value::Null);
        super::files::overlay(&mut merged, &skill);
        map.insert("skills".into(), merged);
    }
    if let Some(Value::Mapping(wave)) = map.remove("wave") {
        for (key, value) in wave {
            if key.as_str() == Some("graph") {
                map.insert("graph".into(), value);
            } else {
                let mut waves = map.remove("waves").unwrap_or(Value::Null);
                if !waves.is_mapping() {
                    waves = Value::Mapping(Mapping::new());
                }
                merge(
                    waves.as_mapping_mut().expect("mapping initialized"),
                    key,
                    value,
                );
                map.insert("waves".into(), waves);
            }
        }
    }
    if let Some(selection) = map.remove(super::REPOSITORIES_ALIAS) {
        map.entry("repositories".into()).or_insert(selection);
    }
    if let Some(graph) = map.remove(super::GRAPH_ALIAS) {
        map.entry("graph".into()).or_insert(graph);
    }
    // Released lf's `graph: auto` is `code` with auto on. Remove once the
    // release reading `auto:` is installed (Task d3af77).
    if map.get("graph").and_then(Value::as_str) == Some("auto") {
        map.insert("graph".into(), "code".into());
        map.entry("auto".into()).or_insert_with(|| "on".into());
    }
    if let Some(waves) = map.get_mut("waves").and_then(Value::as_mapping_mut) {
        for value in waves.values_mut() {
            fold(value);
        }
    }
}

// Insert `value` under `key`, overlaying what a shorthand already declared.
fn merge(map: &mut Mapping, key: Value, value: Value) {
    match map.get_mut(&key) {
        Some(existing) => super::files::overlay(existing, &value),
        None => {
            map.insert(key, value);
        }
    }
}

/// Fold every spelling of the group holding the typed path `parts` into the
/// released layout in `document`, and return the path to edit. Released `lf`
/// silently ignores `repo:`, `skill:` and `wave:` in a committed file, so
/// writers keep the layout both builds read until a release reads the new one
/// (Task 3644a6 moves them to the canonical spellings).
/// Groups the path does not touch keep their spelling.
pub fn gather(document: &mut Value, parts: &[&str], root: Root) -> Vec<String> {
    let (group, rest, inner): (&[&str], &[&str], Root) = match parts {
        ["planning" | "repositories", rest @ ..] => (&parts[..1], rest, Root::General),
        ["skills", _, rest @ ..] => (&parts[..2], rest, Root::General),
        ["graph"] => (parts, &[], root),
        ["waves", _, rest @ ..] => (&parts[..2], rest, Root::Wave),
        _ => return owned(parts),
    };
    // Gather the group's spellings into their own document and fold it, so
    // the same rule as a read decides what the group holds.
    let mut partial = Value::Mapping(Mapping::new());
    for spelling in spellings(group, root) {
        let path: Vec<&str> = spelling.iter().map(String::as_str).collect();
        if let Some(found) = path
            .iter()
            .try_fold(&*document, |value, key| value.get(*key))
            .cloned()
        {
            super::settings::insert(&mut partial, &path, found);
            super::files::remove(document, &path);
        }
    }
    fold(&mut partial);
    let gathered = group
        .iter()
        .try_fold(&partial, |value, key| value.get(*key))
        .cloned()
        .unwrap_or(Value::Null);
    if !gathered.is_null() {
        super::settings::insert(document, group, gathered);
    }
    if rest.is_empty() {
        return owned(group);
    }
    let node = group
        .iter()
        .try_fold(&mut *document, |value, key| value.get_mut(*key));
    let tail = match node {
        Some(node) => gather(node, rest, inner),
        None => owned(rest),
    };
    [owned(group), tail].concat()
}

/// A definition's canonical key and the other spellings `typed` accepts for it.
pub fn shorthands(key: &str) -> Vec<String> {
    let canonical = canonical_key(key);
    let mut shorthands = Vec::new();
    if canonical != key {
        shorthands.push(key.to_owned());
    }
    if key == "repositories" {
        shorthands.push(super::REPOSITORIES_ALIAS.into());
    }
    if key == "planning" {
        shorthands.push("tracker".into());
        shorthands.push("linear.team".into());
    }
    shorthands
}

#[cfg(test)]
mod tests {
    use super::{canonical, fold, gather, typed, Root};
    use serde_yaml_ng::Value;

    fn yaml(text: &str) -> Value {
        serde_yaml_ng::from_str(text).unwrap()
    }

    #[test]
    fn repositories_win_as_a_whole_when_both_spellings_exist() {
        assert_eq!(typed(&["portfolio"]), ["repositories"]);
        let mut document = yaml(
            "portfolio: {mode: manual, paths: [/old]}\nrepositories: {mode: folder}\nagent: pi",
        );
        let expected = yaml("repositories: {mode: folder}\nagent: pi");
        let mut read = document.clone();
        fold(&mut read);
        assert_eq!(read, expected);
        gather(&mut document, &["repositories"], Root::General);
        assert_eq!(document, expected);
    }

    #[test]
    fn every_spelling_names_one_typed_path() {
        for (spelled, expected) in [
            ("repo.tracker.linear.team", "planning.team"),
            ("tracker.git.remote", "planning.remote"),
            ("repo.plan.team", "planning.team"),
            ("plan.team", "planning.team"),
            ("planning.provider", "planning.provider"),
            ("linear.team", "planning.team"),
            ("skill.design.agent", "skills.design.agent"),
            ("skills.design.agent", "skills.design.agent"),
            ("wave.graph", "graph"),
            ("graph", "graph"),
            ("wave.abc.account", "waves.abc.account"),
            (
                "wave.abc.skill.design.agent",
                "waves.abc.skills.design.agent",
            ),
            ("waves.abc.graph", "waves.abc.graph"),
            ("context.docs", "context.docs"),
        ] {
            assert_eq!(super::typed_key(spelled), expected, "{spelled}");
        }
        assert_eq!(
            canonical(&["waves", "abc", "graph"], Root::General),
            ["wave", "abc", "graph"]
        );
        assert_eq!(canonical(&["graph"], Root::Wave), ["graph"]);
        assert_eq!(canonical(&["graph"], Root::General), ["wave", "graph"]);
        assert_eq!(
            typed(&["wave", "abc", "wave", "graph"]),
            ["waves", "abc", "graph"]
        );
    }

    #[test]
    fn released_and_tagged_tracker_spellings_load_the_same_tracker() {
        use crate::config::{Config, TrackerConfig};
        for spelling in [
            "planning: {provider: linear}\nlinear: {team: team-id}",
            "repo: {plan: {provider: linear, team: team-id}}",
            "plan: {provider: linear, team: team-id}",
            "tracker: {linear: {team: team-id}}",
            "repo: {tracker: {linear: {team: team-id}}}",
        ] {
            let mut document = yaml(spelling);
            fold(&mut document);
            let config: Config = serde_yaml_ng::from_value(document).unwrap();
            assert_eq!(
                config.planning_transport(),
                Some(TrackerConfig::Linear {
                    team: Some("team-id".into())
                }),
                "{spelling}"
            );
        }
        let mut document = yaml("tracker: {asana: {team: old}}\nrepo: {tracker: git}");
        fold(&mut document);
        assert_eq!(document, yaml("planning: {provider: git}"));
    }

    #[test]
    fn dotted_edits_switch_trackers_and_write_released_yaml() {
        use crate::config::files::Destination;
        use crate::engine::config::{get, set, unset};
        let repo = tempfile::tempdir().unwrap();
        let dir = repo.path().join(".lf");
        std::fs::create_dir(&dir).unwrap();
        let path = dir.join("config.local.yaml");
        std::fs::write(
            &path,
            "tracker: {git: {remote: upstream, personal: true}}\n",
        )
        .unwrap();
        let private = Destination::PersonalRepository {
            repository: repo.path().into(),
        };
        set(&private, "repo.tracker.git.remote", "origin").unwrap();
        assert_eq!(get(&private, "tracker.git.personal").unwrap().value, true);
        set(&private, "repo.tracker.linear.team", "team-id").unwrap();
        assert_eq!(
            yaml(&std::fs::read_to_string(&path).unwrap()),
            yaml("planning: {provider: linear, team: team-id}")
        );
        assert_eq!(
            get(&private, "repo.tracker").unwrap().value,
            yaml("linear: {team: team-id}")
        );
        assert!(get(&private, "tracker.asana.team").unwrap().value.is_null());
        assert!(set(&private, "tracker.linear.remote", "origin").is_err());
        assert!(get(&private, "tracker.git.team").is_err());
        unset(&private, "tracker.git").unwrap();
        assert_eq!(
            get(&private, "tracker.linear.team").unwrap().value,
            "team-id"
        );
        unset(&private, "tracker.linear.team").unwrap();
        assert_eq!(get(&private, "tracker").unwrap().value, yaml("linear: {}"));
        set(&private, "tracker", "{asana: {team: design}}").unwrap();
        assert_eq!(get(&private, "tracker.asana.team").unwrap().value, "design");
        unset(&private, "repo.tracker").unwrap();
        assert!(get(&private, "tracker").unwrap().value.is_null());
    }

    #[test]
    fn folding_reads_shorthand_canonical_and_released_spellings_as_one_document() {
        let mut document = yaml(
            "planning: {provider: linear}\nlinear: {team: released}\nskills: {design: {agent: codex}}\nskill: {design: {agent: claude}, review: {agent: pi}}\nwave:\n  graph: feature\n  abc: {account: {claude: [me]}, skill: {design: {chrome: false}}}\nwaves:\n  abc: {skills: {design: {agent: codex}}}\n",
        );
        fold(&mut document);
        assert_eq!(
            document,
            yaml(
                "planning: {provider: linear, team: released}\nskills: {design: {agent: claude}, review: {agent: pi}}\ngraph: feature\nwaves:\n  abc: {skills: {design: {agent: codex, chrome: false}}, account: {claude: [me]}}\n"
            )
        );
        let mut explicit =
            yaml("repo: {plan: {provider: linear, team: typed}}\nlinear: {team: released}\n");
        fold(&mut explicit);
        assert_eq!(explicit["planning"]["team"], "typed");
    }

    #[test]
    fn writers_gather_only_the_edited_group_in_the_layout_released_lf_reads() {
        let mut document = yaml(
            "repo: {plan: {provider: linear}}\nlinear: {team: released}\nskill: {design: {agent: codex}}\nagent: claude\n",
        );
        let path = gather(&mut document, &["planning", "team"], Root::General);
        assert_eq!(path, ["planning", "team"]);
        assert_eq!(
            document,
            yaml("planning: {provider: linear, team: released}\nskill: {design: {agent: codex}}\nagent: claude\n")
        );
        let path = gather(
            &mut document,
            &["waves", "abc", "skills", "design", "agent"],
            Root::General,
        );
        assert_eq!(path, ["waves", "abc", "skills", "design", "agent"]);
        assert!(document.get("wave").is_none());
        let mut wave_file = yaml("graph: code\nid: abc\n");
        assert_eq!(gather(&mut wave_file, &["graph"], Root::Wave), ["graph"]);
        assert_eq!(wave_file, yaml("graph: code\nid: abc\n"));
    }

    #[test]
    fn a_released_auto_graph_reads_as_code_with_auto_on() {
        let mut document = yaml("graph: auto\nwaves:\n  abc: {graph: auto}\n");
        fold(&mut document);
        assert_eq!(
            document,
            yaml("graph: code\nauto: on\nwaves:\n  abc: {graph: code, auto: on}\n")
        );
    }

    #[test]
    fn the_canonical_spelling_beats_its_shorthand() {
        let mut document = yaml("plan: {team: short}\nrepo: {plan: {team: long}}\n");
        fold(&mut document);
        assert_eq!(document, yaml("planning: {team: long}\n"));
    }
}
