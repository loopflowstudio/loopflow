//! Source-level focus bindings, including those emitted by page primitives.

use std::collections::{HashMap, HashSet};

use anyhow::{bail, Result};

use super::html::{line_at, Tag};

#[derive(Clone, Copy)]
pub(super) struct Site<'a> {
    pub(super) tag: &'a str,
    pub(super) line: usize,
}

impl std::fmt::Display for Site<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "line {}: <{}>", self.line, self.tag)
    }
}

#[derive(Default)]
pub(super) struct Bindings<'a> {
    panels: Vec<(String, Site<'a>)>,
    triggers: Vec<(String, Site<'a>)>,
}

impl<'a> Bindings<'a> {
    pub(super) fn read(&mut self, source: &str, tag: Tag<'a>) -> Result<()> {
        let attrs = tag.attrs();
        let site = Site {
            tag: tag.name,
            line: line_at(source, tag.start),
        };
        if let Some(key) = attrs.get("data-panel") {
            if !valid_key(key) {
                bail!("{site} data-panel must be one group:key, got {key:?}");
            }
            self.panel(key.clone(), site);
        }
        if let Some(keys) = attrs.get("data-show") {
            let mut keys = keys.split_ascii_whitespace().peekable();
            if keys.peek().is_none() {
                bail!("{site} data-show requires at least one group:key");
            }
            let mut groups = HashSet::new();
            for key in keys {
                if !valid_key(key) {
                    bail!("{site} invalid data-show target {key:?}. Expected group:key");
                }
                let (group, _) = key.split_once(':').expect("validated group:key");
                if !groups.insert(group) {
                    bail!("{site} data-show targets group {group:?} more than once");
                }
                self.trigger(key.to_owned(), site);
            }
        }
        Ok(())
    }

    pub(super) fn panel(&mut self, key: String, site: Site<'a>) {
        self.panels.push((key, site));
    }

    pub(super) fn trigger(&mut self, key: String, site: Site<'a>) {
        self.triggers.push((key, site));
    }

    pub(super) fn check(&self) -> Result<()> {
        let mut panels = HashMap::new();
        for (key, site) in &self.panels {
            if let Some(previous) = panels.insert(key, site) {
                bail!(
                    "{site} duplicate data-panel={key:?} (first declared on line {})",
                    previous.line
                );
            }
        }
        let mut reached = HashSet::new();
        for (key, site) in &self.triggers {
            if !panels.contains_key(key) {
                bail!("{site} data-show targets missing data-panel={key:?}");
            }
            reached.insert(key);
        }
        for (key, site) in &self.panels {
            if !reached.contains(key) {
                bail!("{site} unreachable data-panel={key:?}. Add a data-show trigger");
            }
        }
        Ok(())
    }
}

fn valid_key(key: &str) -> bool {
    key.split_once(':')
        .is_some_and(|(group, key)| valid_name(group) && valid_name(key))
}

pub(super) fn valid_name(name: &str) -> bool {
    !name.is_empty()
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
}
