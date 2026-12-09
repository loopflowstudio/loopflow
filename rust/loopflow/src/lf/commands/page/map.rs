//! Compile authored architecture maps into focus bindings, node boxes and wire data.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::fmt::Write;

use anyhow::{bail, Result};
use serde::Serialize;

use super::html::{escape_html, escape_single_quoted_attr, tags, Site, Source, Tag};
use super::panels::{valid_name, Bindings};

mod routing;

#[cfg(test)]
mod tests;

const MAP_TAGS: &[&str] = &["lf-map", "lf-node", "lf-lens", "lf-tier", "lf-edge"];

pub(super) fn expand_and_check_panels(source: &Source) -> Result<String> {
    let mut bindings = Bindings::default();
    let mut output = String::with_capacity(source.text.len());
    let mut tags = tags(source);
    let mut copied = 0;
    while let Some(tag) = tags.next() {
        if tag.site.name.eq_ignore_ascii_case("lf-map") && !tag.closing {
            let mut parser = Parser {
                source,
                tags: &mut tags,
                cursor: tag.end,
            };
            let map = parser.map(tag)?;
            output.push_str(&source.text[copied..tag.start]);
            map.bind(&mut bindings);
            map.render(&mut output)?;
            copied = parser.cursor;
        } else if MAP_TAGS
            .iter()
            .any(|name| tag.site.name.eq_ignore_ascii_case(name))
        {
            bail!("{} must be inside a matching <lf-map> structure", tag.site);
        } else if !tag.closing && tag.may_bind_panels() {
            bindings.read(tag)?;
        }
    }
    bindings.check()?;
    output.push_str(&source.text[copied..]);
    Ok(output)
}

struct Map<'a> {
    group: String,
    lens_group: String,
    nodes: Vec<Node<'a>>,
    lenses: Vec<Lens<'a>>,
    edges: Vec<Edge>,
}

struct Node<'a> {
    site: Site<'a>,
    key: String,
    title: String,
    kicker: Option<String>,
    delta: Option<String>,
    diff: Option<DiffState>,
    body: &'a str,
}

struct Lens<'a> {
    site: Site<'a>,
    key: String,
    label: String,
    caption: Option<String>,
    tiers: Vec<Tier<'a>>,
}

struct Tier<'a> {
    site: Site<'a>,
    label: Option<String>,
    keys: Vec<&'a str>,
}

struct Edge {
    line: usize,
    from: String,
    to: String,
    dashed: bool,
    direction: Direction,
    diff: Option<DiffState>,
}

/// What a range did to a node or edge, marked in place on the map.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
enum DiffState {
    Added,
    Changed,
    Removed,
}

impl DiffState {
    fn parse(attrs: &BTreeMap<String, String>, at: Site<'_>) -> Result<Option<Self>> {
        Ok(match attrs.get("diff").map(String::as_str) {
            None => None,
            Some("added") => Some(Self::Added),
            Some("changed") => Some(Self::Changed),
            Some("removed") => Some(Self::Removed),
            Some(diff) => bail!("{at} invalid diff={diff:?}. Use added, changed or removed"),
        })
    }

    fn as_str(self) -> &'static str {
        match self {
            Self::Added => "added",
            Self::Changed => "changed",
            Self::Removed => "removed",
        }
    }
}

#[derive(Clone, Copy)]
enum Direction {
    Forward,
    Both,
    None,
}

impl Edge {
    fn description(&self) -> String {
        format!("{} → {} (line {})", self.from, self.to, self.line)
    }
}

struct Parser<'a, 'tags> {
    source: &'a Source,
    tags: &'tags mut dyn Iterator<Item = Tag<'a>>,
    cursor: usize,
}

impl<'a> Parser<'a, '_> {
    fn map(&mut self, tag: Tag<'a>) -> Result<Map<'a>> {
        let at = tag.site;
        let attrs = attributes(tag, &["group", "lens-group"])?;
        let mut map = Map {
            group: name(&attrs, "group", Some("node"), at)?,
            lens_group: name(&attrs, "lens-group", Some("lens"), at)?,
            nodes: Vec::new(),
            lenses: Vec::new(),
            edges: Vec::new(),
        };
        while let Some(child) = self.child(tag)? {
            let at = child.site;
            match child.site.name.to_ascii_lowercase().as_str() {
                "lf-node" => {
                    let attrs = attributes(child, &["key", "title", "kicker", "delta", "diff"])?;
                    map.nodes.push(Node {
                        site: at,
                        key: name(&attrs, "key", None, at)?,
                        title: required(&attrs, "title", at)?.to_owned(),
                        kicker: attrs.get("kicker").cloned(),
                        delta: attrs.get("delta").cloned(),
                        diff: DiffState::parse(&attrs, at)?,
                        body: self.content(child)?.trim(),
                    });
                }
                "lf-lens" => map.lenses.push(self.lens(child)?),
                "lf-edge" => map.edges.push(self.edge(child)?),
                _ => bail!("{at} expected <lf-node>, <lf-lens> or <lf-edge>"),
            }
        }
        map.validate(at)?;
        Ok(map)
    }

    fn lens(&mut self, tag: Tag<'a>) -> Result<Lens<'a>> {
        let at = tag.site;
        let attrs = attributes(tag, &["key", "label", "caption"])?;
        let mut lens = Lens {
            site: at,
            key: name(&attrs, "key", None, at)?,
            label: required(&attrs, "label", at)?.to_owned(),
            caption: attrs.get("caption").cloned(),
            tiers: Vec::new(),
        };
        while let Some(child) = self.child(tag)? {
            let at = child.site;
            if !child.site.name.eq_ignore_ascii_case("lf-tier") {
                bail!("{at} expected <lf-tier> in lens {:?}", lens.key);
            }
            let attrs = attributes(child, &["label"])?;
            let keys: Vec<_> = self.content(child)?.split_ascii_whitespace().collect();
            if keys.is_empty() {
                bail!("{at} empty tier in lens {:?}", lens.key);
            }
            lens.tiers.push(Tier {
                site: at,
                label: attrs.get("label").cloned(),
                keys,
            });
        }
        if lens.tiers.is_empty() {
            bail!("{at} lens {:?} requires at least one <lf-tier>", lens.key);
        }
        Ok(lens)
    }

    fn edge(&mut self, tag: Tag<'a>) -> Result<Edge> {
        let at = tag.site;
        let attrs = attributes(tag, &["from", "to", "dir", "style", "diff"])?;
        let direction = match attrs.get("dir").map(String::as_str) {
            None | Some("forward") => Direction::Forward,
            Some("both") => Direction::Both,
            Some("none") => Direction::None,
            Some(dir) => bail!("{at} invalid dir={dir:?}. Use forward, both or none"),
        };
        let dashed = match attrs.get("style").map(String::as_str) {
            None => false,
            Some("dashed") => true,
            Some(style) => bail!("{at} invalid style={style:?}. Omit style for a solid wire"),
        };
        if self.child(tag)?.is_some() {
            bail!("{at} expected an empty <lf-edge>");
        }
        Ok(Edge {
            line: at.line,
            from: name(&attrs, "from", None, at)?,
            to: name(&attrs, "to", None, at)?,
            dashed,
            direction,
            diff: DiffState::parse(&attrs, at)?,
        })
    }

    fn child(&mut self, parent: Tag<'a>) -> Result<Option<Tag<'a>>> {
        if parent.self_closing {
            return Ok(None);
        }
        let at = parent.site;
        let Some(tag) = self.tags.next() else {
            bail!("{at} missing closing </{}>", parent.site.name);
        };
        let mut between = self.source.text[self.cursor..tag.start].trim();
        while let Some(comment) = between.strip_prefix("<!--") {
            let Some((_, rest)) = comment.split_once("-->") else {
                break;
            };
            between = rest.trim();
        }
        if !between.is_empty() {
            let line = self.source.line(self.cursor);
            bail!("line {line}: unexpected text inside <{}>", parent.site.name);
        }
        self.cursor = tag.end;
        if !tag.closing {
            return Ok(Some(tag));
        }
        if !tag.site.name.eq_ignore_ascii_case(parent.site.name) {
            bail!("{} expected </{}>", tag.site, parent.site.name);
        }
        Ok(None)
    }

    fn content(&mut self, parent: Tag<'a>) -> Result<&'a str> {
        if parent.self_closing {
            return Ok("");
        }
        for tag in &mut *self.tags {
            if tag.closing && tag.site.name.eq_ignore_ascii_case(parent.site.name) {
                self.cursor = tag.end;
                return Ok(&self.source.text[parent.end..tag.start]);
            }
            if MAP_TAGS
                .iter()
                .any(|name| tag.site.name.eq_ignore_ascii_case(name))
            {
                bail!("{} unexpected inside <{}>", tag.site, parent.site.name);
            }
            if !tag.closing {
                let attrs = tag.attrs();
                if attrs.contains_key("data-panel") || attrs.contains_key("data-show") {
                    bail!(
                        "{} focus controls belong outside <{}>",
                        tag.site,
                        parent.site.name
                    );
                }
            }
        }
        bail!("{} missing closing </{}>", parent.site, parent.site.name)
    }
}

fn attributes(tag: Tag<'_>, allowed: &[&str]) -> Result<BTreeMap<String, String>> {
    let attrs = tag.attrs();
    for name in attrs.keys() {
        if !allowed.contains(&name.as_str()) {
            bail!("{} unknown attribute {name:?}", tag.site);
        }
    }
    Ok(attrs)
}

fn required<'a>(attrs: &'a BTreeMap<String, String>, key: &str, at: Site<'_>) -> Result<&'a str> {
    let Some(value) = attrs.get(key).filter(|value| !value.trim().is_empty()) else {
        bail!("{at} requires {key}");
    };
    Ok(value)
}

fn name(
    attrs: &BTreeMap<String, String>,
    key: &str,
    default: Option<&str>,
    at: Site<'_>,
) -> Result<String> {
    let value = match (attrs.get(key), default) {
        (None, Some(value)) => value,
        _ => required(attrs, key, at)?,
    };
    if !valid_name(value) {
        bail!("{at} invalid {key}={value:?}. Use letters, digits, underscores or hyphens");
    }
    Ok(value.to_owned())
}

impl<'a> Map<'a> {
    fn validate(&self, at: Site<'_>) -> Result<()> {
        if self.nodes.is_empty() || self.lenses.is_empty() {
            bail!("{at} requires at least one <lf-node> and one <lf-lens>");
        }
        let mut nodes = HashMap::new();
        for node in &self.nodes {
            if let Some(previous) = nodes.insert(node.key.as_str(), node.site.line) {
                bail!(
                    "{} duplicate node {:?} (first declared on line {previous})",
                    node.site,
                    node.key
                );
            }
        }
        let mut lenses = HashMap::new();
        for lens in &self.lenses {
            if let Some(previous) = lenses.insert(&lens.key, lens.site.line) {
                bail!(
                    "{} duplicate lens {:?} (first declared on line {previous})",
                    lens.site,
                    lens.key
                );
            }
            let mut placed = HashMap::new();
            for tier in &lens.tiers {
                for key in &tier.keys {
                    if !nodes.contains_key(key) {
                        bail!("{} unknown node {key:?} in lens {:?}", tier.site, lens.key);
                    }
                    if let Some(previous) = placed.insert(key, tier.site.line) {
                        bail!("{} node {key:?} appears twice in lens {:?} (first placed on line {previous})", tier.site, lens.key);
                    }
                }
            }
            for node in &self.nodes {
                if !placed.contains_key(&node.key.as_str()) {
                    bail!(
                        "{} lens {:?} is missing node {:?} from line {}",
                        lens.site,
                        lens.key,
                        node.key,
                        node.site.line
                    );
                }
            }
        }
        let mut edges = HashSet::new();
        for edge in &self.edges {
            let (from, to) = (edge.from.as_str(), edge.to.as_str());
            for key in [from, to] {
                if !nodes.contains_key(key) {
                    bail!("line {}: <lf-edge> unknown node {key:?}", edge.line);
                }
            }
            if from == to {
                bail!("line {}: <lf-edge> self-loop on {from:?}", edge.line);
            }
            if !edges.insert((from.min(to), from.max(to))) {
                bail!("line {}: <lf-edge> duplicate connection {from} → {to}. Use dir=\"both\" for two arrows", edge.line);
            }
        }
        Ok(())
    }

    fn bind(&self, bindings: &mut Bindings<'a>) {
        for node in &self.nodes {
            bindings.trigger(format!("{}:{}", self.group, node.key), node.site);
        }
        if self.lenses.len() > 1 {
            for lens in &self.lenses {
                let key = format!("{}:{}", self.lens_group, lens.key);
                bindings.trigger(key.clone(), lens.site);
                bindings.panel(key, lens.site);
            }
        }
    }

    fn render(&self, output: &mut String) -> Result<()> {
        let nodes: HashMap<_, _> = self
            .nodes
            .iter()
            .map(|node| (node.key.as_str(), node))
            .collect();
        output.push_str("<div class=\"lf-map\">\n");
        if self.lenses.len() > 1 {
            output.push_str("<div class=\"lf-seg\" aria-label=\"Map lens\">\n");
            for lens in &self.lenses {
                writeln!(
                    output,
                    "<button type=\"button\" data-show=\"{}:{}\">{}</button>",
                    self.lens_group,
                    lens.key,
                    escape_html(&lens.label)
                )?;
            }
            output.push_str("</div>\n");
        }
        for lens in &self.lenses {
            let wires = routing::wires(lens, &self.edges)?;
            write!(output, "<div class=\"lf-map-lens\"")?;
            if self.lenses.len() > 1 {
                write!(output, " data-panel=\"{}:{}\"", self.lens_group, lens.key)?;
            }
            writeln!(
                output,
                " data-lf-edges='{}'>",
                escape_single_quoted_attr(&serde_json::to_string(&wires)?)
            )?;
            if let Some(caption) = &lens.caption {
                text_element(output, "p", "lf-map-caption", caption)?;
            }
            let columns = lens
                .tiers
                .iter()
                .map(|tier| tier.keys.len())
                .max()
                .expect("validated tiers");
            writeln!(
                output,
                "<div class=\"lf-map-stage\" style=\"--lf-map-columns: {columns}\">"
            )?;
            output.push_str("<svg class=\"lf-map-wires\" aria-hidden=\"true\"></svg>\n");
            for tier in &lens.tiers {
                output.push_str("<div class=\"lf-map-row\">\n");
                if let Some(label) = &tier.label {
                    text_element(output, "p", "lf-map-tier-label", label)?;
                }
                output.push_str("<div class=\"lf-map-tier\">\n");
                for key in &tier.keys {
                    let node = nodes[key];
                    write!(output, "<button type=\"button\" class=\"lf-map-node\" data-lf-node=\"{key}\" data-show=\"{}:{key}\"", self.group)?;
                    if let Some(diff) = node.diff {
                        write!(output, " data-lf-diff=\"{}\"", diff.as_str())?;
                    }
                    output.push_str(">\n");
                    if let Some(kicker) = &node.kicker {
                        text_element(output, "span", "lf-kicker", kicker)?;
                    }
                    text_element(output, "strong", "lf-map-title", &node.title)?;
                    if !node.body.is_empty() {
                        writeln!(output, "<span class=\"lf-map-detail\">{}</span>", node.body)?;
                    }
                    if let Some(delta) = &node.delta {
                        text_element(output, "span", "lf-delta", delta)?;
                    }
                    output.push_str("</button>\n");
                }
                output.push_str("</div>\n</div>\n");
            }
            output.push_str("</div>\n</div>\n");
        }
        output.push_str("</div>\n");
        Ok(())
    }
}

fn text_element(out: &mut String, tag: &str, class: &str, text: &str) -> std::fmt::Result {
    writeln!(
        out,
        "<{tag} class=\"{class}\">{}</{tag}>",
        escape_html(text)
    )
}
