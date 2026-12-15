//! Best-effort file reads. Setters keep using the strict parser before writing.
use std::path::Path;

use serde_yaml_ng::{Mapping, Value};
use yaml_edit::{ParseErrorKind, YamlFile, YamlNode};

pub fn parse(text: &str, path: &Path) -> Mapping {
    let (mapping, _, skips) = _parse(text);
    for skip in skips {
        warn(path, Some(skip.line), skip.reason);
    }
    mapping
}

#[derive(Debug, PartialEq)]
struct Skip {
    line: usize,
    reason: &'static str,
}

fn _parse(text: &str) -> (Mapping, String, Vec<Skip>) {
    let mut lines: Vec<_> = text.split('\n').collect();
    let mut skips = Vec::new();
    loop {
        let source = lines.join("\n");
        let error = match serde_yaml_ng::from_str::<Value>(&source) {
            Ok(Value::Null) => return (Mapping::new(), source, skips),
            Ok(Value::Mapping(value)) => return (value, source, skips),
            Ok(_) => {
                skips.push(Skip {
                    line: 1,
                    reason: "skipping content that is not a configuration mapping",
                });
                return (Mapping::new(), source, skips);
            }
            Err(error) => error,
        };
        // yaml-edit counts a tab as one byte of indentation. Its tree can put
        // unrelated keys in the same mapping and report a spurious duplicate.
        let (start, end, reason) = if let Some(start) = _tab_indentation_line(&lines, &error) {
            let end = _tab_entry_end(&lines, start);
            let reason = if end == start + 1 {
                "skipping malformed YAML entry with invalid tab indentation"
            } else {
                "skipping malformed YAML entry with invalid tab indentation and its indented contents"
            };
            (start, end, reason)
        } else {
            let Some(start) = _malformed_line(&source, &lines, &error) else {
                return (Mapping::new(), source, skips);
            };
            let indentation = _indent(lines[start]);
            let end = (start + 1..lines.len())
                .find(|&i| _meaningful(lines[i]) && _indent(lines[i]) <= indentation)
                .unwrap_or(lines.len());
            (
                start,
                end,
                "skipping malformed YAML entry and its indented contents",
            )
        };
        skips.push(Skip {
            line: start + 1,
            reason,
        });
        lines[start..end].fill("");
    }
}

fn _leading_whitespace(line: &str) -> &str {
    &line[..line.len() - line.trim_start_matches([' ', '\t']).len()]
}

fn _tab_indentation_line(lines: &[&str], error: &serde_yaml_ng::Error) -> Option<usize> {
    let location = error.location()?;
    let index = location.line() - 1;
    let indent = _leading_whitespace(lines.get(index)?);
    (indent.as_bytes().get(location.column() - 1) == Some(&b'\t')).then_some(index)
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
        .filter(|line| _meaningful(line) && !_leading_whitespace(line).contains('\t'));
    let Some(prev) = ancestors.next() else {
        return 0;
    };
    let header = _last_token(prev);
    if header.ends_with(':') || header == "-" {
        return _indent(prev);
    }
    // Follow the open indentation levels back to the shallowest one
    // beyond the known spaces. A tab has no fixed width in YAML.
    std::iter::once(prev)
        .chain(ancestors)
        .map(_indent)
        .take_while(|&depth| depth > spaces_before_tab)
        .min()
        .unwrap_or(0)
}

fn _tab_entry_end(lines: &[&str], start: usize) -> usize {
    let line = lines[start];
    if !_meaningful(line) || _single_line_entry(line) {
        return start + 1;
    }
    let prefix = _leading_whitespace(line);
    let floor = _tab_floor(
        &lines[..start],
        prefix.find('\t').expect("tab in indentation"),
    );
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
            let item = line[indent.len()..].split_whitespace().next() == Some("-");
            let (depth, sequence) = *first_child.get_or_insert((indent.len(), item));
            if indent.len() < depth || (indent.len() == depth && sequence && !item) {
                break;
            }
        }
        end = i + 1;
    }
    end
}

fn _malformed_line(source: &str, lines: &[&str], error: &serde_yaml_ng::Error) -> Option<usize> {
    let parsed = YamlFile::parse(source);
    let root = parsed.tree().document().and_then(|doc| doc.as_mapping());
    let diagnostic = parsed.positioned_errors().first();
    let offset = root.as_ref().and_then(|map| {
        let node = YamlNode::Mapping(map.clone());
        _duplicate(&node).or_else(|| diagnostic.and_then(|error| _malformed_start(&node, error)))
    });
    let line = root
        .is_none()
        .then(|| {
            lines
                .iter()
                .position(|line| _meaningful(line))
                .map(|index| index + 1)
        })
        .flatten()
        .or_else(|| {
            offset
                .map(|offset| yaml_edit::byte_offset_to_line_column(source, offset).line)
                .or_else(|| diagnostic.map(|error| error.start_position(source).line))
                .or_else(|| error.location().map(|location| location.line()))
        })
        .unwrap_or(1);
    (0..line.min(lines.len()))
        .rev()
        .find(|&i| _meaningful(lines[i]))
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
        let parsed = YamlFile::parse(&text);
        let root = parsed.tree().document()?.as_mapping()?;
        super::keys::spellings(
            &keys.iter().map(String::as_str).collect::<Vec<_>>(),
            super::keys::Root::General,
        )
        .into_iter()
        .find_map(|spelling| {
            let mut map = root.clone();
            for (index, name) in spelling.iter().enumerate() {
                let (key, value) = (&map).into_iter().find(|(key, _)| {
                    serde_yaml_ng::from_str::<String>(&key.to_string())
                        .ok()
                        .as_ref()
                        == Some(name)
                })?;
                if index + 1 == spelling.len() {
                    return Some(
                        yaml_edit::byte_offset_to_line_column(
                            &text,
                            key.byte_range().start as usize,
                        )
                        .line,
                    );
                }
                map = value.as_mapping()?.clone();
            }
            None
        })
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

    fn assert_tab_skip(text: &str, expected: &str, line: usize, children: bool) {
        let (mapping, _, skips) = super::_parse(text);
        assert_eq!(
            Value::Mapping(mapping),
            serde_yaml_ng::from_str::<Value>(expected).unwrap(),
            "{text}"
        );
        let reason = if children {
            "skipping malformed YAML entry with invalid tab indentation and its indented contents"
        } else {
            "skipping malformed YAML entry with invalid tab indentation"
        };
        assert_eq!(skips, [super::Skip { line, reason }], "{text}");
    }

    #[test]
    fn tab_recovery_removes_only_the_offending_entry_at_each_depth() {
        for width in [2, 4] {
            let indent = " ".repeat(width);
            for parents in [&["skills"][..], &["graphs", "code", "steps"]] {
                let mut prefix = String::new();
                for (depth, key) in parents.iter().enumerate() {
                    prefix.push_str(&format!("{}{key}:\n", indent.repeat(depth)));
                }
                let key = indent.repeat(parents.len());
                let child = format!("{key}{indent}");
                let entry =
                    |i| format!("{key}route-{i:02}:\n{child}agents: [codex:{i}, claude:{i}]\n");
                for i in [0, 22, 44] {
                    let before = prefix.clone() + &(0..i).map(entry).collect::<String>();
                    let after = (i + 1..45).map(entry).collect::<String>() + "agents: [pi]\n";
                    let line = before.lines().count() + 1;
                    let header = format!("{key}route-{i:02}:\n");
                    let value = format!("agents: [codex:{i}, claude:{i}]\n");
                    assert_tab_skip(
                        &format!("{before}{header}\t{value}{after}"),
                        &format!("{before}{header}{after}"),
                        line + 1,
                        false,
                    );
                    for nested in [&child[..], "\t\t"] {
                        assert_tab_skip(
                            &format!("{before}\troute-{i:02}:\n{nested}{value}{after}"),
                            &format!("{before}{after}"),
                            line,
                            true,
                        );
                    }
                    assert_tab_skip(
                        &format!("{before}\t# comment\n{}{after}", entry(i)),
                        &format!("{before}{}{after}", entry(i)),
                        line,
                        false,
                    );
                }
            }
        }
    }

    #[test]
    fn tab_recovery_keeps_settings_in_the_same_skill_and_sequence() {
        let before = "skills:\n  qa:\n    chrome: true\n";
        let after = "    yolo: false\n  design:\n    agent: claude:opus\n";
        for (bad, children) in [
            ("  \tagents: [codex, claude]\n", false),
            ("\tland: null # inherit\n", false),
            ("\tagents:\n    - codex\n    - claude\n", true),
            ("\tagents:\n      - codex\n      - claude\n", true),
            ("\tmessage: >- # folded\n      text\n", true),
            ("\tagents: [\n      codex, claude]\n", true),
        ] {
            assert_tab_skip(
                &format!("{before}{bad}{after}"),
                &format!("{before}{after}"),
                4,
                children,
            );
        }
        let before = "skills:\n  qa:\n    agents:\n      - codex\n";
        let after = "      - claude\n";
        assert_tab_skip(
            &format!("{before}\t- pi\n{after}"),
            &format!("{before}{after}"),
            5,
            false,
        );
    }

    #[test]
    fn ambiguous_tab_header_never_transfers_settings_to_the_previous_skill() {
        let before = "skills:\n  qa:\n    chrome: true\n";
        let after = "  design:\n    agent: claude:opus\n";
        assert_tab_skip(
            &format!("{before}\tbroken:\n    agents: [codex, claude]\n{after}"),
            &format!("{before}{after}"),
            4,
            true,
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
        assert_tab_skip(&format!("{text}\tbroken: secret\n"), text, 9, false);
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
