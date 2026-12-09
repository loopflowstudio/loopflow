//! Unified diff parsing and `<lf-diff>` / `<lf-file>` rendering for `lf page build`.

use std::collections::hash_map::Entry;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fmt::Write as _;
use std::path::Path;
use std::sync::LazyLock;

use anyhow::{bail, Context, Result};
use loopflow_execution::ops::task::checkout_file_diff;
use regex::Regex;

use super::html::{escape_html, find_next_element, line_at, validate_repo_relative, ElementMatch};

static HUNK_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^@@ -(\d+)(?:,\d+)? \+(\d+)(?:,\d+)? @@").expect("hunk regex"));

pub(super) struct DiffExpander<'a> {
    repo_root: &'a Path,
    base: &'a str,
    cache: HashMap<String, ParsedDiff>,
}

impl<'a> DiffExpander<'a> {
    pub(super) fn new(repo_root: &'a Path, base: &'a str) -> Self {
        Self {
            repo_root,
            base,
            cache: HashMap::new(),
        }
    }

    pub(super) fn expand_diffs(&mut self, input: &str) -> Result<String> {
        let mut out = String::with_capacity(input.len());
        let mut cursor = 0;
        while let Some(tag) = find_next_element(input, cursor, "lf-diff")? {
            out.push_str(&input[cursor..tag.start]);
            let line = line_at(input, tag.start);
            let args = parse_block_args(input, &tag, "lf-diff", line)?;
            let parsed = self.get_diff(&args.path, "lf-diff", line)?;
            if parsed.hunks.is_empty() {
                if !self.repo_root.join(&args.path).exists() {
                    bail!(
                        "line {line}: <lf-diff path=\"{}\"> path does not exist in repository",
                        args.path
                    );
                }
                bail!(
                    "line {line}: <lf-diff path=\"{}\"> has no diff against base `{}`",
                    args.path,
                    self.base
                );
            }
            out.push_str(&render_diff_block(
                &args.path,
                args.range,
                parsed,
                &args.notes,
                line,
            )?);
            cursor = tag.end;
        }
        out.push_str(&input[cursor..]);
        Ok(out)
    }

    pub(super) fn expand_files(&mut self, input: &str) -> Result<String> {
        let mut out = String::with_capacity(input.len());
        let mut cursor = 0;
        while let Some(tag) = find_next_element(input, cursor, "lf-file")? {
            out.push_str(&input[cursor..tag.start]);
            let line = line_at(input, tag.start);
            let args = parse_block_args(input, &tag, "lf-file", line)?;
            let content = if args.at_base {
                self.base_content(&args.path, line)?
            } else {
                self.working_content(&args.path, line)?
            };
            let changes = if args.inline {
                Some(self.get_diff(&args.path, "lf-file", line)?)
            } else {
                None
            };
            out.push_str(&render_file_block(
                &args.path,
                &content,
                args.range,
                changes,
                &args.notes,
                args.at_base,
                line,
            )?);
            cursor = tag.end;
        }
        out.push_str(&input[cursor..]);
        Ok(out)
    }

    fn working_content(&self, path: &str, line: usize) -> Result<String> {
        let full =
            self.repo_root.join(path).canonicalize().with_context(|| {
                format!("line {line}: could not resolve <lf-file path=\"{path}\">")
            })?;
        if !full.starts_with(self.repo_root) || !full.is_file() {
            bail!("line {line}: <lf-file path=\"{path}\"> must resolve to a file inside the repository");
        }
        std::fs::read_to_string(&full)
            .with_context(|| format!("line {line}: failed to read <lf-file path=\"{path}\">"))
    }

    /// The file as the build base had it, so rewritten and deleted files can still be shown.
    fn base_content(&self, path: &str, line: usize) -> Result<String> {
        if self.base.starts_with('-') {
            bail!(
                "line {line}: <lf-file rev=\"base\"> base `{}` is not a revision",
                self.base
            );
        }
        let output = std::process::Command::new("git")
            .arg("-C")
            .arg(self.repo_root)
            .arg("show")
            .arg(format!("{}:{path}", self.base))
            .output()
            .with_context(|| {
                format!("line {line}: could not run git for <lf-file path=\"{path}\" rev=\"base\">")
            })?;
        if !output.status.success() {
            bail!(
                "line {line}: <lf-file path=\"{path}\" rev=\"base\"> does not exist at base `{}`",
                self.base
            );
        }
        String::from_utf8(output.stdout).map_err(|_| {
            anyhow::anyhow!("line {line}: <lf-file path=\"{path}\" rev=\"base\"> is not UTF-8 text")
        })
    }

    /// One git diff per path per build, shared by `<lf-diff>` and `<lf-file changes="inline">`.
    /// An unchanged path caches an empty diff.
    fn get_diff(&mut self, path: &str, elem: &str, line: usize) -> Result<&ParsedDiff> {
        match self.cache.entry(path.to_owned()) {
            Entry::Occupied(entry) => Ok(entry.into_mut()),
            Entry::Vacant(entry) => {
                let snapshot =
                    checkout_file_diff(self.repo_root, self.base, path).map_err(|err| {
                        anyhow::anyhow!("line {line}: <{elem} path=\"{path}\"> failed: {err}")
                    })?;
                if snapshot.binary {
                    bail!("line {line}: <{elem} path=\"{path}\"> is a binary file");
                }
                Ok(entry.insert(parse_unified_diff(&snapshot.patch)))
            }
        }
    }
}

struct CodeBlockArgs {
    path: String,
    range: Option<(usize, usize)>,
    inline: bool,
    at_base: bool,
    notes: Vec<LineNote>,
}

fn parse_block_args(
    input: &str,
    tag: &ElementMatch,
    elem: &str,
    line: usize,
) -> Result<CodeBlockArgs> {
    let path = tag
        .attrs
        .get("path")
        .cloned()
        .ok_or_else(|| anyhow::anyhow!("line {line}: <{elem}> requires a `path` attribute"))?;
    validate_repo_relative(&path, elem, line)?;
    let range = tag
        .attrs
        .get("lines")
        .map(|raw| parse_line_range(raw, elem, line))
        .transpose()?;
    let inline = match tag.attrs.get("changes").map(String::as_str) {
        None => false,
        Some("inline") if elem == "lf-file" => true,
        Some(other) => bail!(
            "line {line}: <{elem} changes=\"{other}\"> is invalid. Only <lf-file changes=\"inline\"> exists"
        ),
    };
    let at_base = match tag.attrs.get("rev").map(String::as_str) {
        None => false,
        Some("base") if elem == "lf-file" => true,
        Some(other) => bail!(
            "line {line}: <{elem} rev=\"{other}\"> is invalid. Only <lf-file rev=\"base\"> exists"
        ),
    };
    if at_base && inline {
        bail!("line {line}: <lf-file rev=\"base\"> cannot combine with changes=\"inline\"");
    }
    let notes = parse_lf_notes(&input[tag.inner.clone()], line)?;
    Ok(CodeBlockArgs {
        path,
        range,
        inline,
        at_base,
        notes,
    })
}

#[derive(Debug, Clone)]
struct ParsedDiff {
    hunks: Vec<DiffHunk>,
}

#[derive(Debug, Clone)]
struct DiffHunk {
    header: String,
    lines: Vec<DiffLine>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum DiffLineKind {
    Context,
    Add,
    Del,
}

#[derive(Debug, Clone)]
struct DiffLine {
    kind: DiffLineKind,
    old_line: Option<usize>,
    new_line: Option<usize>,
    text: String,
}

fn parse_unified_diff(patch: &str) -> ParsedDiff {
    let mut hunks = Vec::new();
    let mut current: Option<DiffHunk> = None;
    let mut old_ln = 0usize;
    let mut new_ln = 0usize;

    for raw_line in patch.lines() {
        if let Some(caps) = HUNK_RE.captures(raw_line) {
            if let Some(hunk) = current.take() {
                hunks.push(hunk);
            }
            old_ln = caps[1].parse().unwrap_or(1);
            new_ln = caps[2].parse().unwrap_or(1);
            current = Some(DiffHunk {
                header: raw_line.to_owned(),
                lines: Vec::new(),
            });
            continue;
        }
        let Some(hunk) = current.as_mut() else {
            continue;
        };
        if let Some(rest) = raw_line.strip_prefix('+') {
            hunk.lines.push(DiffLine {
                kind: DiffLineKind::Add,
                old_line: None,
                new_line: Some(new_ln),
                text: rest.to_owned(),
            });
            new_ln += 1;
        } else if let Some(rest) = raw_line.strip_prefix('-') {
            hunk.lines.push(DiffLine {
                kind: DiffLineKind::Del,
                old_line: Some(old_ln),
                new_line: None,
                text: rest.to_owned(),
            });
            old_ln += 1;
        } else if let Some(rest) = raw_line.strip_prefix(' ') {
            hunk.lines.push(DiffLine {
                kind: DiffLineKind::Context,
                old_line: Some(old_ln),
                new_line: Some(new_ln),
                text: rest.to_owned(),
            });
            old_ln += 1;
            new_ln += 1;
        } else if raw_line.starts_with("diff --git") {
            if let Some(done) = current.take() {
                hunks.push(done);
            }
        }
    }
    if let Some(hunk) = current {
        hunks.push(hunk);
    }
    ParsedDiff { hunks }
}

#[derive(Debug, Clone, Copy)]
enum NoteTarget {
    NewLine(usize),
    OldLine(usize),
}

struct LineNote {
    target: NoteTarget,
    html: String,
    source_line: usize,
}

fn parse_lf_notes(inner: &str, parent_line: usize) -> Result<Vec<LineNote>> {
    let mut notes = Vec::new();
    let mut cursor = 0;
    while let Some(el) = find_next_element(inner, cursor, "lf-note")? {
        let note_line = parent_line + line_at(inner, el.start) - 1;
        let target = if let Some(line_str) = el.attrs.get("line") {
            let n = line_str.parse::<usize>().map_err(|_| {
                anyhow::anyhow!(
                    "line {note_line}: <lf-note line=\"{line_str}\"> must be a positive integer"
                )
            })?;
            NoteTarget::NewLine(n)
        } else if let Some(old_str) = el.attrs.get("old-line") {
            let n = old_str.parse::<usize>().map_err(|_| {
                anyhow::anyhow!(
                    "line {note_line}: <lf-note old-line=\"{old_str}\"> must be a positive integer"
                )
            })?;
            NoteTarget::OldLine(n)
        } else {
            bail!("line {note_line}: <lf-note> requires `line` or `old-line`");
        };
        notes.push(LineNote {
            target,
            html: inner[el.inner].trim().to_owned(),
            source_line: note_line,
        });
        cursor = el.end;
    }
    Ok(notes)
}

fn parse_line_range(raw: &str, elem: &str, line: usize) -> Result<(usize, usize)> {
    let trimmed = raw.trim();
    if let Some((a, b)) = trimmed.split_once('-') {
        let start: usize = a.trim().parse().map_err(|_| {
            anyhow::anyhow!("line {line}: <{elem} lines=\"{raw}\"> invalid start line")
        })?;
        let end: usize = b.trim().parse().map_err(|_| {
            anyhow::anyhow!("line {line}: <{elem} lines=\"{raw}\"> invalid end line")
        })?;
        if start == 0 || end < start {
            bail!("line {line}: <{elem} lines=\"{raw}\"> range must be 1-based with start <= end");
        }
        Ok((start, end))
    } else {
        let single: usize = trimmed.parse().map_err(|_| {
            anyhow::anyhow!("line {line}: <{elem} lines=\"{raw}\"> invalid line number")
        })?;
        if single == 0 {
            bail!("line {line}: <{elem} lines=\"{raw}\"> line numbers are 1-based");
        }
        Ok((single, single))
    }
}

fn render_diff_block(
    path: &str,
    range: Option<(usize, usize)>,
    parsed: &ParsedDiff,
    notes: &[LineNote],
    elem_line: usize,
) -> Result<String> {
    let mut rows = String::new();
    let mut matched_lines = 0usize;
    let mut matched_notes: BTreeSet<usize> = BTreeSet::new();

    for hunk in &parsed.hunks {
        let selected: Vec<&DiffLine> = hunk
            .lines
            .iter()
            .filter(|dl| match range {
                None => true,
                Some((start, end)) => {
                    dl.new_line.is_some_and(|n| (start..=end).contains(&n))
                        || dl.old_line.is_some_and(|o| (start..=end).contains(&o))
                }
            })
            .collect();
        if selected.is_empty() {
            continue;
        }
        let _ = writeln!(
            rows,
            "<tr class=\"lf-hunk\"><td colspan=\"4\">{}</td></tr>",
            escape_html(&hunk.header)
        );
        for dl in selected {
            matched_lines += 1;
            let (cls, sign) = match dl.kind {
                DiffLineKind::Add => ("lf-add", "+"),
                DiffLineKind::Del => ("lf-del", "-"),
                DiffLineKind::Context => ("lf-ctx", " "),
            };
            let old_str = dl.old_line.map(|n| n.to_string()).unwrap_or_default();
            let new_str = dl.new_line.map(|n| n.to_string()).unwrap_or_default();
            let mut row_attrs = String::new();
            if let Some(o) = dl.old_line {
                let _ = write!(row_attrs, " data-old-line=\"{o}\"");
            }
            if let Some(n) = dl.new_line {
                let _ = write!(row_attrs, " data-line=\"{n}\"");
            }
            let _ = writeln!(
                rows,
                "<tr class=\"{cls} lf-code-row\"{row_attrs}><td class=\"lf-ln lf-ln-old\">{old_str}</td><td class=\"lf-ln lf-ln-new\">{new_str}</td><td class=\"lf-sign\">{sign}</td><td>{}</td></tr>",
                escape_html(&dl.text)
            );
            emit_matching_notes(
                &mut rows,
                notes,
                &mut matched_notes,
                4,
                |target| match target {
                    NoteTarget::NewLine(n) => dl.new_line == Some(n),
                    NoteTarget::OldLine(o) => dl.old_line == Some(o),
                },
            );
        }
    }

    if matched_lines == 0 {
        let range_label = range
            .map(|(a, b)| format!(" lines=\"{a}-{b}\""))
            .unwrap_or_default();
        bail!(
            "line {elem_line}: <lf-diff path=\"{path}\"{range_label}> matched no lines in the diff"
        );
    }

    for (idx, note) in notes.iter().enumerate() {
        if !matched_notes.contains(&idx) {
            let label = match note.target {
                NoteTarget::NewLine(n) => format!("line=\"{n}\""),
                NoteTarget::OldLine(o) => format!("old-line=\"{o}\""),
            };
            bail!(
                "line {}: <lf-note {label}> does not match any rendered line in <lf-diff path=\"{path}\">",
                note.source_line
            );
        }
    }

    Ok(wrap_codeblock(path, range, false, !notes.is_empty(), &rows))
}

fn render_file_block(
    path: &str,
    content: &str,
    range: Option<(usize, usize)>,
    changes: Option<&ParsedDiff>,
    notes: &[LineNote],
    at_base: bool,
    elem_line: usize,
) -> Result<String> {
    for note in notes {
        if matches!(note.target, NoteTarget::OldLine(_)) {
            bail!(
                "line {}: <lf-note old-line=…> is only valid inside <lf-diff>, not <lf-file>",
                note.source_line
            );
        }
    }

    let all_lines: Vec<&str> = content.lines().collect();
    let (start, end) = match range {
        Some((s, e)) => {
            if s > all_lines.len() {
                bail!(
                    "line {elem_line}: <lf-file path=\"{path}\" lines=\"{s}-{e}\"> starts past end of file ({} lines)",
                    all_lines.len()
                );
            }
            (s, e.min(all_lines.len()))
        }
        None => (1, all_lines.len()),
    };

    let mut rows = String::new();
    let mut matched_notes: BTreeSet<usize> = BTreeSet::new();
    let (added, deleted) = changes.map(inline_changes).unwrap_or_default();
    // Deleted lines sit after working-tree line `p` (0 = top of file). They show between two
    // rendered lines, or just above the first one when an added line replaced them.
    let emit_deleted = |rows: &mut String, p: usize| {
        for text in deleted.get(&p).into_iter().flatten() {
            let _ = writeln!(
                rows,
                "<tr class=\"lf-del lf-code-row\"><td class=\"lf-ln lf-ln-single\"></td><td>{}</td></tr>",
                escape_html(text)
            );
        }
    };
    if range.is_none() || added.contains(&start) {
        emit_deleted(&mut rows, start - 1);
    }
    for line_no in start..=end {
        let text = all_lines.get(line_no - 1).copied().unwrap_or("");
        let class = if added.contains(&line_no) {
            "lf-add lf-code-row"
        } else {
            "lf-code-row"
        };
        let line_attr = if at_base {
            "data-old-line"
        } else {
            "data-line"
        };
        let _ = writeln!(
            rows,
            "<tr class=\"{class}\" {line_attr}=\"{line_no}\"><td class=\"lf-ln lf-ln-single\">{line_no}</td><td>{}</td></tr>",
            escape_html(text)
        );
        emit_matching_notes(
            &mut rows,
            notes,
            &mut matched_notes,
            2,
            |target| matches!(target, NoteTarget::NewLine(n) if n == line_no),
        );
        if line_no < end || range.is_none() {
            emit_deleted(&mut rows, line_no);
        }
    }

    for (idx, note) in notes.iter().enumerate() {
        if !matched_notes.contains(&idx) {
            let NoteTarget::NewLine(n) = note.target else {
                continue;
            };
            bail!(
                "line {}: <lf-note line=\"{n}\"> is outside rendered lines {start}-{end} of <lf-file path=\"{path}\">",
                note.source_line
            );
        }
    }

    Ok(wrap_codeblock(
        path,
        range,
        at_base,
        !notes.is_empty(),
        &rows,
    ))
}

/// Working-tree lines the diff added, and the deleted lines keyed by the working-tree line they follow.
fn inline_changes(parsed: &ParsedDiff) -> (BTreeSet<usize>, BTreeMap<usize, Vec<&str>>) {
    let mut added = BTreeSet::new();
    let mut deleted: BTreeMap<usize, Vec<&str>> = BTreeMap::new();
    for hunk in &parsed.hunks {
        let header_start = HUNK_RE
            .captures(&hunk.header)
            .and_then(|caps| caps[2].parse::<usize>().ok())
            .unwrap_or(1);
        // A hunk that keeps no new-side line is a pure deletion; its header names the line it follows.
        let mut after = hunk
            .lines
            .iter()
            .find_map(|line| line.new_line)
            .map_or(header_start, |first| first - 1);
        for line in &hunk.lines {
            match line.kind {
                DiffLineKind::Del => deleted.entry(after).or_default().push(&line.text),
                DiffLineKind::Add => {
                    added.insert(line.new_line.expect("added line has a new number"));
                    after = line.new_line.expect("added line has a new number");
                }
                DiffLineKind::Context => {
                    after = line.new_line.expect("context line has a new number")
                }
            }
        }
    }
    (added, deleted)
}

fn emit_matching_notes(
    rows: &mut String,
    notes: &[LineNote],
    matched: &mut BTreeSet<usize>,
    colspan: usize,
    mut matches: impl FnMut(NoteTarget) -> bool,
) {
    for (idx, note) in notes.iter().enumerate() {
        if matches(note.target) {
            matched.insert(idx);
            let _ = writeln!(
                rows,
                "<tr class=\"lf-line-note\" data-notes><td colspan=\"{colspan}\">{}</td></tr>",
                note.html
            );
        }
    }
}

fn wrap_codeblock(
    path: &str,
    range: Option<(usize, usize)>,
    at_base: bool,
    has_notes: bool,
    rows: &str,
) -> String {
    let range_suffix = range
        .map(|(a, b)| {
            if a == b {
                format!(":{a}")
            } else {
                format!(":{a}-{b}")
            }
        })
        .unwrap_or_default();
    let base_suffix = if at_base { " at base" } else { "" };
    let toggle = if has_notes {
        "<button type=\"button\" class=\"lf-btn-quiet\" data-notes-toggle>Hide line notes</button>"
    } else {
        ""
    };
    let escaped = escape_html(path);
    format!(
        "<div class=\"lf-codeblock\" data-path=\"{escaped}\"><div class=\"lf-codeblock-header\"><span class=\"lf-codeblock-path\">{escaped}{range_suffix}{base_suffix}</span>{toggle}</div><div class=\"lf-codeblock-scroll\"><table class=\"lf-code-table\"><tbody>\n{rows}</tbody></table></div></div>"
    )
}

#[cfg(test)]
mod tests {
    use super::{parse_unified_diff, render_diff_block, render_file_block};

    #[test]
    fn unified_diff_parser_tracks_old_and_new_line_numbers() {
        let patch = "\
diff --git a/src/a.rs b/src/a.rs
--- a/src/a.rs
+++ b/src/a.rs
@@ -10,3 +10,4 @@ fn demo() {
 let x = 1;
-let old = 2;
+let new = 2;
+let extra = 3;
 let tail = 4;
";
        let parsed = parse_unified_diff(patch);
        assert_eq!(parsed.hunks.len(), 1);
        let lines = &parsed.hunks[0].lines;
        assert_eq!(lines[0].old_line, Some(10));
        assert_eq!(lines[0].new_line, Some(10));
        assert_eq!(lines[1].old_line, Some(11));
        assert_eq!(lines[1].new_line, None);
        assert_eq!(lines[2].old_line, None);
        assert_eq!(lines[2].new_line, Some(11));
        assert_eq!(lines[3].new_line, Some(12));
        assert_eq!(lines[4].old_line, Some(12));
        assert_eq!(lines[4].new_line, Some(13));

        let html = render_diff_block("src/a.rs", None, &parsed, &[], 1).unwrap();
        assert!(html.contains(r#"data-path="src/a.rs""#));
        assert!(html.contains(r#"class="lf-ctx lf-code-row" data-old-line="10" data-line="10""#));
        assert!(html.contains(r#"class="lf-del lf-code-row" data-old-line="11""#));
        assert!(!html.contains(r#"class="lf-del lf-code-row" data-old-line="11" data-line="#));
        assert!(html.contains(r#"class="lf-add lf-code-row" data-line="11""#));

        let file_html =
            render_file_block("src/a.rs", "one\ntwo\n", Some((1, 2)), None, &[], false, 1).unwrap();
        assert!(file_html.contains(r#"data-path="src/a.rs""#));
        assert!(file_html.contains(r#"<tr class="lf-code-row" data-line="1">"#));
        assert!(file_html.contains(r#"<tr class="lf-code-row" data-line="2">"#));
    }

    const CHANGES: &str = "\
@@ -1,5 +1,5 @@
 one
-two
+TWO
 three
-four
 five
";

    #[test]
    fn inline_changes_mark_added_lines_and_place_deleted_ones_between_rendered_lines() {
        let parsed = parse_unified_diff(CHANGES);
        let content = "one\nTWO\nthree\nfive\n";
        let html = render_file_block("a.rs", content, None, Some(&parsed), &[], false, 1).unwrap();
        let rows: Vec<&str> = html.lines().filter(|l| l.starts_with("<tr")).collect();
        let kinds: Vec<&str> = rows
            .iter()
            .map(|r| {
                if r.contains("lf-add") {
                    "add"
                } else if r.contains("lf-del") {
                    "del"
                } else {
                    "ctx"
                }
            })
            .collect();
        // one, [two deleted], TWO added is shown as del-then-add, three, [four deleted], five
        assert_eq!(kinds, ["ctx", "del", "add", "ctx", "del", "ctx"]);

        // Deletions outside the excerpt stay out; the replaced line at the start still shows.
        let excerpt =
            render_file_block("a.rs", content, Some((2, 3)), Some(&parsed), &[], false, 1).unwrap();
        assert_eq!(excerpt.matches("lf-del").count(), 1, "{excerpt}");
        let tail =
            render_file_block("a.rs", content, Some((3, 4)), Some(&parsed), &[], false, 1).unwrap();
        assert_eq!(tail.matches("lf-del").count(), 1, "{tail}");
        let head =
            render_file_block("a.rs", content, Some((1, 1)), Some(&parsed), &[], false, 1).unwrap();
        assert_eq!(head.matches("lf-del").count(), 0, "{head}");
    }

    #[test]
    fn inline_changes_with_an_empty_diff_render_like_a_plain_file() {
        let unchanged = parse_unified_diff("");
        let content = "one\ntwo\n";
        let plain = render_file_block("a.rs", content, None, None, &[], false, 1).unwrap();
        let inline =
            render_file_block("a.rs", content, None, Some(&unchanged), &[], false, 1).unwrap();
        assert_eq!(plain, inline);
    }
}
