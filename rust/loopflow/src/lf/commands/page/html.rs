//! Minimal HTML tag/attribute scanning, escaping, and path utilities for `lf page build`.

use std::collections::BTreeMap;
use std::ops::Range;
use std::path::{Component, Path};

use anyhow::{bail, Result};
use scraper::{ElementRef, Html, Selector};

pub(super) struct ElementMatch {
    pub(super) start: usize,
    pub(super) end: usize,
    pub(super) attrs: BTreeMap<String, String>,
    pub(super) inner: Range<usize>,
}

/// Each run of bytes maps to one authored line. Template text shares its
/// invocation's line, even across newlines; copied slots retain their own lines.
#[derive(Default)]
pub(super) struct Source {
    pub(super) text: String,
    lines: Vec<(usize, usize)>, // (expanded byte offset, authored line)
}

impl Source {
    pub(super) fn authored(text: &str) -> Self {
        let mut source = Self::component(text, 1);
        for (line, (newline, _)) in text.match_indices('\n').enumerate() {
            source.lines.push((newline + 1, line + 2));
        }
        source
    }

    pub(super) fn component(text: &str, line: usize) -> Self {
        Self {
            text: text.to_owned(),
            lines: vec![(0, line)],
        }
    }

    pub(super) fn line(&self, offset: usize) -> usize {
        let next = self.lines.partition_point(|&(start, _)| start <= offset);
        self.lines[next - 1].1
    }

    pub(super) fn append(&mut self, source: &Self, range: Range<usize>) {
        if range.is_empty() {
            return;
        }
        let offset = self.text.len();
        let next = source
            .lines
            .partition_point(|&(start, _)| start <= range.start);
        self.lines.push((offset, source.lines[next - 1].1));
        for &(start, line) in &source.lines[next..] {
            if start >= range.end {
                break;
            }
            self.lines.push((offset + (start - range.start), line));
        }
        self.text.push_str(&source.text[range]);
    }

    pub(super) fn whole(&mut self, source: &Self) {
        self.append(source, 0..source.text.len());
    }
}

#[derive(Clone, Copy)]
pub(super) struct Site<'a> {
    pub(super) name: &'a str,
    pub(super) line: usize,
}

impl std::fmt::Display for Site<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "line {}: <{}>", self.line, self.name)
    }
}

#[derive(Clone, Copy)]
pub(super) struct Tag<'a> {
    pub(super) site: Site<'a>,
    pub(super) start: usize,
    pub(super) end: usize,
    pub(super) closing: bool,
    pub(super) self_closing: bool,
    attrs: &'a str,
    attrs_start: usize,
}

impl<'a> Tag<'a> {
    pub(super) fn attrs(self) -> BTreeMap<String, String> {
        let mut attrs = BTreeMap::new();
        for (name, value, _) in attributes(self.attrs) {
            attrs
                .entry(name.to_ascii_lowercase())
                .or_insert_with(|| unescape_html_attr(value));
        }
        attrs
    }

    pub(super) fn attributes(self) -> impl Iterator<Item = (&'a str, &'a str, Range<usize>)> {
        attributes(self.attrs).map(move |(name, value, range)| {
            (
                name,
                value,
                range.start + self.attrs_start..range.end + self.attrs_start,
            )
        })
    }

    pub(super) fn attribute(self, name: &str) -> Option<(Range<usize>, &'a str)> {
        self.attributes()
            .find(|(attr, _, _)| attr.eq_ignore_ascii_case(name))
            .map(|(_, value, range)| (range, value))
    }

    pub(super) fn may_bind_panels(self) -> bool {
        self.attrs
            .as_bytes()
            .windows(5)
            .any(|part| part.eq_ignore_ascii_case(b"data-"))
    }
}

/// Scan markup once, leaving examples and inert text out of compiler checks.
pub(super) fn tags(source: &Source) -> impl Iterator<Item = Tag<'_>> {
    let input = &source.text;
    let mut cursor = 0;
    let mut inert: Option<(&str, usize)> = None;
    std::iter::from_fn(move || {
        while let Some(offset) = input[cursor..].find('<') {
            let start = cursor + offset;
            cursor = start + 1;
            let rest = &input[cursor..];
            if let Some(comment) = rest.strip_prefix("!--") {
                cursor = comment
                    .find("-->")
                    .map_or(input.len(), |end| cursor + end + 6);
                continue;
            }
            let closing = rest.starts_with('/');
            let name_start = cursor + usize::from(closing);
            let tail = &input[name_start..];
            if !tail.starts_with(|c: char| c.is_ascii_alphabetic()) {
                continue;
            }
            let name_len = tail
                .find(|c: char| c.is_ascii_whitespace() || matches!(c, '/' | '>'))
                .unwrap_or(tail.len());
            let name = &tail[..name_len];
            let (end, self_closing, attrs) = scan_opening_tag_end(input, name_start + name_len)?;
            cursor = end;
            if let Some((container, depth)) = &mut inert {
                if name.eq_ignore_ascii_case(container) {
                    if closing {
                        *depth -= 1;
                        if *depth == 0 {
                            inert = None;
                        }
                    } else if !self_closing {
                        *depth += 1;
                    }
                }
                continue;
            }
            if !closing && !self_closing {
                inert = ["pre", "code", "template"]
                    .into_iter()
                    .find(|container| name.eq_ignore_ascii_case(container))
                    .map(|container| (container, 1));
                if ["textarea", "title"]
                    .iter()
                    .any(|raw| name.eq_ignore_ascii_case(raw))
                {
                    cursor = raw_text_end(input, end, name);
                }
            }
            return Some(Tag {
                site: Site {
                    name,
                    line: source.line(start),
                },
                start,
                end,
                closing,
                self_closing,
                attrs,
                attrs_start: end - 1 - input[name_start + name_len..end - 1].trim_start().len(),
            });
        }
        None
    })
}

fn raw_text_end(input: &str, start: usize, name: &str) -> usize {
    input[start..]
        .match_indices("</")
        .find_map(|(offset, _)| {
            let name_start = start + offset + 2;
            let rest = &input[name_start..];
            let head = rest.get(..name.len())?;
            let tail = &rest[name.len()..];
            if head.eq_ignore_ascii_case(name)
                && tail.starts_with(|c: char| c.is_ascii_whitespace() || matches!(c, '>' | '/'))
            {
                scan_opening_tag_end(input, name_start + name.len()).map(|(end, _, _)| end)
            } else {
                None
            }
        })
        .unwrap_or(input.len())
}

pub(super) fn line_at(text: &str, byte_offset: usize) -> usize {
    text[..byte_offset.min(text.len())]
        .bytes()
        .filter(|&b| b == b'\n')
        .count()
        + 1
}

pub(super) fn validate_repo_relative(path: &str, elem: &str, line: usize) -> Result<()> {
    let p = Path::new(path);
    if p.is_absolute()
        || p.components().any(|c| {
            matches!(
                c,
                Component::ParentDir | Component::RootDir | Component::Prefix(_)
            )
        })
    {
        bail!("line {line}: <{elem} path=\"{path}\"> must be a repository-relative path");
    }
    Ok(())
}

pub(super) fn find_next_element(
    input: &str,
    from: usize,
    tag_name: &str,
) -> Result<Option<ElementMatch>> {
    let close_needle = format!("</{tag_name}>");
    let open_len = tag_name.len() + 1;
    let Some(start) = find_open_tag_start(input, from, tag_name) else {
        return Ok(None);
    };
    let Some((open_end, self_closing, attr_str)) = scan_opening_tag_end(input, start + open_len)
    else {
        let line = line_at(input, start);
        bail!("line {line}: unclosed `<{tag_name}>` opening tag");
    };
    let attrs = attributes(attr_str)
        .map(|(name, value, _)| (name.to_owned(), unescape_html_attr(value)))
        .collect();
    if self_closing {
        return Ok(Some(ElementMatch {
            start,
            end: open_end,
            attrs,
            inner: open_end..open_end,
        }));
    }

    // Track nesting depth in case of nested same-named elements (e.g. components).
    let mut depth = 1usize;
    let mut scan = open_end;
    while depth > 0 {
        let next_open = find_open_tag_start(input, scan, tag_name);
        let next_close = input[scan..].find(&close_needle).map(|off| scan + off);
        match (next_open, next_close) {
            (Some(o), Some(c)) if o < c => {
                let Some((nested_end, nested_self_closing, _)) =
                    scan_opening_tag_end(input, o + open_len)
                else {
                    let line = line_at(input, o);
                    bail!("line {line}: unclosed `<{tag_name}>` opening tag");
                };
                if !nested_self_closing {
                    depth += 1;
                }
                scan = nested_end;
            }
            (_, Some(c)) => {
                depth -= 1;
                if depth == 0 {
                    return Ok(Some(ElementMatch {
                        start,
                        end: c + close_needle.len(),
                        attrs,
                        inner: open_end..c,
                    }));
                }
                scan = c + close_needle.len();
            }
            (_, None) => {
                let line = line_at(input, start);
                bail!("line {line}: missing closing `</{tag_name}>` tag");
            }
        }
    }
    Ok(None)
}

fn find_open_tag_start(input: &str, from: usize, tag_name: &str) -> Option<usize> {
    let needle = format!("<{tag_name}");
    let mut search = from;
    while let Some(rel) = input[search..].find(&needle) {
        let start = search + rel;
        let after = start + needle.len();
        if matches!(
            input.as_bytes().get(after).copied(),
            Some(b' ' | b'\t' | b'\n' | b'\r' | b'>' | b'/')
        ) {
            return Some(start);
        }
        search = after;
    }
    None
}

fn scan_opening_tag_end(input: &str, from: usize) -> Option<(usize, bool, &str)> {
    let bytes = input.as_bytes();
    let mut quote: Option<u8> = None;
    for (offset, &b) in bytes[from..].iter().enumerate() {
        let i = from + offset;
        if let Some(q) = quote {
            if b == q {
                quote = None;
            }
        } else if b == b'\'' || b == b'"' {
            quote = Some(b);
        } else if b == b'>' {
            let prev = input[from..i].trim_end();
            let self_closing = prev.strip_suffix('/').is_some_and(|before| {
                before.is_empty()
                    || before
                        .ends_with(|c: char| c.is_ascii_whitespace() || matches!(c, '"' | '\''))
            });
            let attr_str = if self_closing {
                &prev[..prev.len() - 1]
            } else {
                prev
            }
            .trim();
            return Some((i + 1, self_closing, attr_str));
        }
    }
    None
}

fn attributes(mut rest: &str) -> impl Iterator<Item = (&str, &str, Range<usize>)> {
    let total = rest.len();
    std::iter::from_fn(move || loop {
        if rest.is_empty() {
            return None;
        }
        let original = rest;
        let name_end = rest
            .find(|c: char| c.is_ascii_whitespace() || c == '=')
            .unwrap_or(rest.len());
        let (name, tail) = rest.split_at(name_end);
        rest = tail.trim_start_matches(|c: char| c.is_ascii_whitespace());
        let mut value = "";
        if let Some(tail) = rest.strip_prefix('=') {
            let tail = tail.trim_start_matches(|c: char| c.is_ascii_whitespace());
            if let Some(quote @ ('"' | '\'')) = tail.chars().next() {
                let tail = &tail[1..];
                let end = tail.find(quote)?;
                value = &tail[..end];
                rest = &tail[end + 1..];
            } else {
                let end = tail
                    .find(|c: char| c.is_ascii_whitespace())
                    .unwrap_or(tail.len());
                (value, rest) = tail.split_at(end);
            }
        }
        rest = rest.trim_start_matches(|c: char| c.is_ascii_whitespace());
        if !name.is_empty() {
            let start = total - original.len();
            let len = original[..original.len() - rest.len()].trim_end().len();
            return Some((name, value, start..start + len));
        }
    })
}

pub(super) fn enclosing_tag_name(input: &str, pos: usize) -> Option<&str> {
    let lt = input[..pos].rfind('<')?;
    let rest = input[lt + 1..pos].trim_start();
    let end = rest
        .find(|c: char| !(c.is_ascii_alphanumeric() || c == '-' || c == '_'))
        .unwrap_or(rest.len());
    let name = &rest[..end];
    (!name.is_empty()).then_some(name)
}

pub(super) fn inside_template(element: ElementRef<'_>) -> bool {
    element
        .ancestors()
        .filter_map(ElementRef::wrap)
        .any(|ancestor| ancestor.value().name() == "template")
}

pub(super) fn extract_title(document: &Html) -> Option<String> {
    let selector = Selector::parse("h1").expect("static heading selector");
    let heading = document
        .select(&selector)
        .find(|element| !inside_template(*element))?;
    loopflow_execution::git::scratch::page_title_text(&heading.text().collect::<String>())
}

pub(super) fn escape_html(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&#39;")
}

pub(super) fn escape_single_quoted_attr(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('\'', "&#39;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

pub(super) fn unescape_html_attr(text: &str) -> String {
    text.replace("&quot;", "\"")
        .replace("&#39;", "'")
        .replace("&apos;", "'")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&amp;", "&")
}
