//! Best-effort file reads. Setters keep using the strict parser before writing.
use std::ops::Range;
use std::path::Path;

use serde_yaml_ng::{Mapping, Value};
use yaml_edit::{ParseErrorKind, YamlFile, YamlNode};

pub fn parse(text: &str, path: &Path) -> Mapping {
    parse_preferences(text, path).0
}

pub(super) fn parse_preferences(text: &str, path: &Path) -> (Mapping, bool) {
    let (mapping, _, skips) = _parse(text);
    let skipped_tracker = skips.iter().any(|skip| skip.tracker);
    for skip in skips {
        warn(path, Some(skip.lines.start + 1), skip.reason);
    }
    (mapping, skipped_tracker)
}

#[derive(Debug, PartialEq)]
struct Skip {
    tracker: bool,
    lines: Range<usize>,
    reason: &'static str,
}

fn _parse(text: &str) -> (Mapping, String, Vec<Skip>) {
    let mut source = text.to_owned();
    let mut skips = Vec::new();
    let mapping = loop {
        let error = match serde_yaml_ng::from_str::<Value>(&source) {
            Ok(Value::Mapping(mapping)) => break mapping,
            Ok(Value::Null) => break Mapping::new(),
            Ok(_) => {
                skips.push(Skip {
                    tracker: false,
                    lines: 0..source.lines().count(),
                    reason: "skipping content that is not a configuration mapping",
                });
                break Mapping::new();
            }
            Err(error) => error,
        };
        let mut lines: Vec<_> = source.split('\n').collect();
        let Some(skip) = _malformed_entry(&source, &lines, &error) else {
            break Mapping::new();
        };
        lines[skip.lines.clone()].fill("");
        source = lines.join("\n");
        skips.push(skip);
    };
    (mapping, source, skips)
}

fn _malformed_entry(source: &str, lines: &[&str], error: &serde_yaml_ng::Error) -> Option<Skip> {
    // yaml-edit counts a tab as one byte of indentation. Its tree can put
    // unrelated keys in the same mapping and report a spurious duplicate.
    let (skipped, reason) = if let Some(lines) = _tab_entry(lines, error) {
        let reason = if lines.len() == 1 {
            "skipping malformed YAML entry with invalid tab indentation"
        } else {
            "skipping malformed YAML entry with invalid tab indentation and its indented contents"
        };
        (lines, reason)
    } else {
        let start = _malformed_line(source, lines, error)?;
        let indentation = _indent(lines[start]);
        let end = (start + 1..lines.len())
            .find(|&i| _meaningful(lines[i]) && _indent(lines[i]) <= indentation)
            .unwrap_or(lines.len());
        (
            start..end,
            "skipping malformed YAML entry and its indented contents",
        )
    };
    // Inspect just the enclosing block. An earlier unclosed sequence can
    // swallow this entire declaration in the full document's syntax tree.
    let root = (0..=skipped.start)
        .rev()
        .filter(|&i| _meaningful(lines[i]))
        .min_by_key(|&i| _indent(lines[i]))
        .unwrap_or(skipped.start);
    let block = lines[root..skipped.end].join("\n");
    let tracker = _setting_lines(&block, &["planning"])
        .iter()
        .any(|range| range.end > skipped.start - root);
    Some(Skip {
        lines: skipped,
        reason,
        tracker,
    })
}

fn _leading_whitespace(line: &str) -> &str {
    &line[..line.len() - line.trim_start_matches([' ', '\t']).len()]
}

fn _last_token(line: &str) -> &str {
    line.split_whitespace()
        .take_while(|token| !token.starts_with('#'))
        .last()
        .unwrap_or_default()
}

fn _single_line_entry(line: &str) -> bool {
    // On their own, block headers parse as null and scalar headers as "".
    let complete = |value: &Value| match value {
        Value::Null => matches!(_last_token(line), "null" | "Null" | "NULL" | "~"),
        Value::String(s) if s.is_empty() => !_last_token(line).starts_with(['|', '>']),
        _ => true,
    };
    match serde_yaml_ng::from_str::<Value>(line.trim_start()) {
        Ok(Value::Mapping(map)) => map.len() == 1 && map.values().all(complete),
        Ok(Value::Sequence(items)) => {
            matches!(items.as_slice(), [item] if !item.is_mapping() && complete(item))
        }
        _ => false,
    }
}

fn _tab_floor(previous: &[&str], spaces_before_tab: usize) -> usize {
    let mut ancestors = previous
        .iter()
        .rev()
        .copied()
        .filter(|line| _meaningful(line) && !_leading_whitespace(line).contains('\t'))
        .peekable();
    let Some(prev) = ancestors.peek() else {
        return 0;
    };
    let header = _last_token(prev);
    if header.ends_with(':') || header == "-" {
        return _indent(prev);
    }
    // Follow the open indentation levels back to the shallowest one
    // beyond the known spaces. A tab has no fixed width in YAML.
    ancestors
        .map(_indent)
        .take_while(|&depth| depth > spaces_before_tab)
        .min()
        .unwrap_or(0)
}

fn _tab_entry(lines: &[&str], error: &serde_yaml_ng::Error) -> Option<Range<usize>> {
    let location = error.location()?;
    let start = location.line() - 1;
    let line = *lines.get(start)?;
    let prefix = _leading_whitespace(line);
    if prefix.as_bytes().get(location.column() - 1) != Some(&b'\t') {
        return None;
    }
    if !_meaningful(line) || _single_line_entry(line) {
        return Some(start..start + 1);
    }
    let floor = _tab_floor(&lines[..start], prefix.find('\t')?);
    let mut tab_children = false;
    let mut first_child = None;
    let mut end = start + 1;
    for (i, line) in lines.iter().enumerate().skip(start + 1) {
        if !_meaningful(line) {
            continue;
        }
        let indent = _leading_whitespace(line);
        if indent.contains('\t') {
            if !indent.starts_with(prefix) || indent == prefix {
                break;
            }
            tab_children = true;
        } else {
            if tab_children || indent.len() <= floor {
                break;
            }
            // YAML permits a sequence at the same depth as its owning key.
            // The next mapping key at that depth belongs to the parent.
            let item = line.split_whitespace().next() == Some("-");
            let (depth, sequence) = *first_child.get_or_insert((indent.len(), item));
            if indent.len() < depth || (indent.len() == depth && sequence && !item) {
                break;
            }
        }
        end = i + 1;
    }
    Some(start..end)
}

fn _malformed_line(source: &str, lines: &[&str], error: &serde_yaml_ng::Error) -> Option<usize> {
    let parsed = YamlFile::parse(source);
    let Some(map) = parsed.tree().document().and_then(|doc| doc.as_mapping()) else {
        return lines.iter().position(|line| _meaningful(line));
    };
    let node = YamlNode::Mapping(map);
    let diagnostic = parsed.positioned_errors().first();
    let line = _duplicate(&node)
        .or_else(|| diagnostic.and_then(|error| _malformed_start(&node, error)))
        .map(|offset| yaml_edit::byte_offset_to_line_column(source, offset).line)
        .or_else(|| diagnostic.map(|error| error.start_position(source).line))
        .or_else(|| error.location().map(|location| location.line()))
        .unwrap_or(1);
    lines[..line.min(lines.len())]
        .iter()
        .rposition(|line| _meaningful(line))
}

fn _meaningful(line: &str) -> bool {
    !line.trim().is_empty() && !line.trim_start().starts_with('#')
}

fn _indent(line: &str) -> usize {
    line.len() - line.trim_start().len()
}

fn _children(node: &YamlNode) -> Vec<YamlNode> {
    match node {
        YamlNode::Mapping(map) => map.into_iter().map(|(_, value)| value).collect(),
        YamlNode::Sequence(sequence) => sequence.into_iter().collect(),
        _ => Vec::new(),
    }
}

fn _duplicate(node: &YamlNode) -> Option<usize> {
    if let YamlNode::Mapping(map) = node {
        let mut seen = Vec::new();
        for (key, _) in map {
            if let Ok(value) = serde_yaml_ng::from_str::<Value>(&key.to_string()) {
                if seen.contains(&value) {
                    return Some(key.byte_range().start as usize);
                }
                seen.push(value);
            }
        }
    }
    _children(node).iter().find_map(_duplicate)
}

fn _malformed_start(node: &YamlNode, error: &yaml_edit::PositionedParseError) -> Option<usize> {
    let range = node.byte_range();
    if error.range.start < range.start || error.range.start > range.end {
        return None;
    }
    if let Some(offset) = _children(node)
        .iter()
        .find_map(|child| _malformed_start(child, error))
    {
        return Some(offset);
    }
    let text = node.to_string();
    let text = text.trim();
    let unclosed = (text.starts_with('[') && !text.ends_with(']'))
        || (text.starts_with('{') && !text.ends_with('}'))
        || (matches!(error.kind, ParseErrorKind::UnterminatedString) && node.is_scalar());
    unclosed.then_some(range.start as usize)
}

pub fn warn(path: &Path, line: Option<usize>, reason: &str) {
    let location = line.map(|line| format!(":{line}")).unwrap_or_default();
    eprintln!("warning: {}{location}: {reason}", path.display());
}

// Include duplicate declarations. Recovery may drop any one of them.
fn _setting_lines(text: &str, keys: &[&str]) -> Vec<Range<usize>> {
    fn visit(map: &yaml_edit::Mapping, path: &[String], found: &mut impl FnMut(usize, usize)) {
        let Some((name, rest)) = path.split_first() else {
            return;
        };
        for (key, value) in map {
            if serde_yaml_ng::from_str::<String>(&key.to_string())
                .ok()
                .as_ref()
                != Some(name)
            {
                continue;
            }
            if rest.is_empty() {
                let start = key.byte_range().start;
                let end = value.byte_range().end.max(key.byte_range().end);
                found(start as usize, end as usize);
            } else if let Some(child) = value.as_mapping() {
                visit(child, rest, found);
            }
        }
    }

    let mut ranges = Vec::new();
    let parsed = YamlFile::parse(text);
    if let Some(root) = parsed.tree().document().and_then(|doc| doc.as_mapping()) {
        let line = |offset| yaml_edit::byte_offset_to_line_column(text, offset).line;
        for spelling in super::keys::spellings(keys, super::keys::Root::General) {
            visit(&root, &spelling, &mut |start, end| {
                ranges.push(line(start) - 1..line(end - 1));
            });
        }
    }
    ranges
}

pub(super) fn warn_setting(path: &Path, keys: &[String], reason: &str) {
    let (file, keys) = path
        .to_str()
        .and_then(|path| path.rsplit_once("#waves."))
        .map(|(file, id)| {
            let mut source_keys = vec!["waves".into(), id.into()];
            source_keys.extend_from_slice(keys);
            (std::path::PathBuf::from(file), source_keys)
        })
        .unwrap_or_else(|| (path.to_owned(), keys.to_vec()));
    let line = crate::observe::read_to_string(&file).ok().and_then(|text| {
        let (_, text, _) = _parse(&text);
        _setting_lines(&text, &keys.iter().map(String::as_str).collect::<Vec<_>>())
            .first()
            .map(|range| range.start + 1)
    });
    warn(
        &file,
        line,
        &format!(
            "skipping {}: {reason}",
            if keys.is_empty() {
                "entry".into()
            } else {
                keys.join(".")
            }
        ),
    );
}

#[cfg(test)]
mod tests {
    use super::parse;
    use serde_yaml_ng::Value;
    use std::path::Path;

    fn assert_tab_skip(before: &str, broken: &str, after: &str) {
        let text = format!("{before}{broken}{after}");
        let (mapping, _, skips) = super::_parse(&text);
        assert_eq!(
            Value::Mapping(mapping),
            serde_yaml_ng::from_str::<Value>(&format!("{before}{after}")).unwrap(),
            "{text}"
        );
        let start = before.lines().count();
        let lines = start..start + broken.lines().count();
        let reason = if lines.len() == 1 {
            "skipping malformed YAML entry with invalid tab indentation"
        } else {
            "skipping malformed YAML entry with invalid tab indentation and its indented contents"
        };
        assert_eq!(
            skips,
            [super::Skip {
                lines,
                reason,
                tracker: false
            }],
            "{text}"
        );
    }

    #[test]
    fn tab_recovery_removes_only_the_offending_entry_at_each_depth() {
        for indent in ["  ", "    "] {
            let graph = format!("graphs:\n{indent}code:\n{indent}{indent}steps:\n");
            for (parent, depth) in [("skills:\n", 1), (graph.as_str(), 3)] {
                let key = indent.repeat(depth);
                let child = format!("{key}{indent}");
                let first = format!("{key}qa:\n{child}agents: [codex]\n");
                let last = format!("{key}design:\n{child}agents: [claude]\n");
                for (left, right) in [("", last.as_str()), (&first, &last), (&first, "")] {
                    let before = format!("{parent}{left}");
                    let after = format!("{right}agents: [pi]\n");
                    assert_tab_skip(
                        &format!("{before}{key}broken:\n"),
                        "\tagents: [codex, claude]\n",
                        &after,
                    );
                    for nested in [child.as_str(), "\t\t"] {
                        assert_tab_skip(
                            &before,
                            &format!("\tbroken:\n{nested}agents: [codex, claude]\n"),
                            &after,
                        );
                    }
                    assert_tab_skip(
                        &before,
                        "\t# comment\n",
                        &format!("{key}keep:\n{child}agent: codex\n{after}"),
                    );
                }
            }
        }
    }

    #[test]
    fn tab_recovery_keeps_settings_in_the_same_skill_and_sequence() {
        let before = "skills:\n  qa:\n    chrome: true\n";
        let after = "    yolo: false\n  design:\n    agent: claude:opus\n";
        for broken in [
            "  \tagents: [codex, claude]\n",
            "\tland: null # inherit\n",
            "\tagents:\n    - codex\n    - claude\n",
            "\tagents:\n      - codex\n      - claude\n",
            "\tmessage: >- # folded\n      text\n",
            "\tagents: [\n      codex, claude]\n",
        ] {
            assert_tab_skip(before, broken, after);
        }
        assert_tab_skip(
            "skills:\n  qa:\n    agents:\n      - codex\n",
            "\t- pi\n",
            "      - claude\n",
        );
    }

    #[test]
    fn ambiguous_tab_header_never_transfers_settings_to_the_previous_skill() {
        assert_tab_skip(
            "skills:\n  qa:\n    chrome: true\n",
            "\tbroken:\n    agents: [codex, claude]\n",
            "  design:\n    agent: claude:opus\n",
        );
    }

    #[test]
    fn valid_tabs_keep_yaml_semantics_during_recovery() {
        let text = "name: 'two\twords'\nquoted: \"a\n\tb\"\nflow: [a,\n\tb]\nmessage: |\n  a\tb\nnext:\ttrue\n";
        let (mapping, _, skips) = super::_parse(text);
        assert!(skips.is_empty());
        assert_eq!(
            Value::Mapping(mapping),
            serde_yaml_ng::from_str::<Value>(text).unwrap()
        );
        assert_tab_skip(text, "\tbroken: secret\n", "");
    }

    #[test]
    fn tracker_errors_survive_recovery_of_sibling_preferences() {
        for broken in [
            "planning: [unclosed",
            "plan: [unclosed",
            "repo: {tracker: [unclosed",
            "repo:\n  plan:\n    provider: [unclosed",
            "tracker:\n  linear:\n    team: [unclosed",
            "planning: {provider: linear}\nlinear:\n  team: [unclosed",
            "planning: {provider: linear}\nplanning: {provider: asana}",
            "planning:\n\tprovider: linear",
            "'tracker': [unclosed",
            "broken: [unclosed\nplanning: [unclosed",
        ] {
            let text = format!("skills:\n  qa:\n    agent: codex\n{broken}\nchrome: true\n");
            let (map, skipped) = super::parse_preferences(&text, Path::new("config.yaml"));
            assert!(skipped, "{broken}");
            assert_eq!(map["skills"]["qa"]["agent"], "codex");
            assert_eq!(map["chrome"], true);
        }
    }

    #[test]
    fn unrelated_yaml_recovery_leaves_tracker_selection_alone() {
        for broken in [
            "skills:\n  tracker:\n    agent: [unclosed",
            "skills:\n  planning: [unclosed",
            "tracker: {linear: {}}\nbroken: [unclosed",
            "repo:\n  tracker: {linear: {}}\n  broken: [unclosed",
            "message: |\n  planning: [literal\nbroken: [unclosed",
            "planning: null\nbroken: [unclosed",
        ] {
            assert!(
                !super::parse_preferences(broken, Path::new("config.yaml")).1,
                "{broken}"
            );
        }
    }

    #[test]
    fn malformed_entries_leave_valid_settings_before_and_after_them() {
        for broken in [
            "broken line",
            "broken: [unclosed",
            "broken: \"unclosed",
            "??? junk",
            "broken\n  agent: claude:fable",
        ] {
            let text = format!("default_agent: codex\n{broken}\nchrome: true\n");
            let value = Value::Mapping(parse(&text, Path::new("config.yaml")));
            assert_eq!(value["default_agent"], "codex", "{text}");
            assert_eq!(value["chrome"], true, "{text}");
            assert!(value.get("agent").is_none(), "{text}");
        }
        let value = parse(
            "broken line\ndefault_agent: codex\n",
            Path::new("config.yaml"),
        );
        assert_eq!(value["default_agent"], "codex");
    }

    #[test]
    fn nested_malformed_entries_keep_their_siblings_and_parent() {
        let value = Value::Mapping(parse("skills:\n  kickoff:\n    agent: claude:fable\n    broken line\n  qa:\n    agent: claude:opus\nchrome: true\n", Path::new("config.yaml")));
        assert_eq!(value["skills"]["kickoff"]["agent"], "claude:fable");
        assert_eq!(value["skills"]["qa"]["agent"], "claude:opus");
        assert_eq!(value["chrome"], true);
    }

    #[test]
    fn duplicate_entries_keep_the_first_value_and_later_settings() {
        let value = parse(
            "default_agent: codex\ndefault_agent: claude\nchrome: true\n",
            Path::new("config.yaml"),
        );
        assert_eq!(value["default_agent"], "codex");
        assert_eq!(value["chrome"], true);
    }

    #[test]
    fn comments_and_valid_multiline_values_keep_yaml_semantics() {
        let text = "# ignored\ncontext:\n  docs: [\n    'a:b.md',\n    c.md\n  ]\nmessage: |\n  not a mapping: at all\n  # inside the string\nchrome: true # comment\n";
        let expected: Value = serde_yaml_ng::from_str(text).unwrap();
        assert_eq!(
            Value::Mapping(parse(text, Path::new("config.yaml"))),
            expected
        );
        let text = "message: |+\n  trailing newlines\n\n";
        assert_eq!(
            Value::Mapping(parse(text, Path::new("config.yaml"))),
            serde_yaml_ng::from_str::<Value>(text).unwrap()
        );
    }
}
