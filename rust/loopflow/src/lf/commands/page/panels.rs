//! Source-level focus bindings, including those emitted by page primitives.

use std::collections::{HashMap, HashSet};

use anyhow::{bail, Result};

use super::html::{Site, Tag};

#[derive(Default)]
pub(super) struct Bindings<'a> {
    maps: Vec<(String, usize)>,
    panels: Vec<(String, Site<'a>)>,
    triggers: Vec<(String, Site<'a>)>,
}

impl<'a> Bindings<'a> {
    pub(super) fn read(&mut self, tag: Tag<'a>) -> Result<()> {
        let site = tag.site;
        let attrs = tag.attrs();
        if let Some(key) = attrs.get("data-panel") {
            if !valid_key(key) {
                bail!("{site} data-panel must be one group:key, got {key:?}");
            }
            self.panels.push((key.clone(), site));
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

    pub(super) fn map_group(&mut self, group: String, line: usize) {
        self.maps.push((group, line));
    }

    pub(super) fn trigger(&mut self, key: String, site: Site<'a>) {
        self.triggers.push((key, site));
    }

    pub(super) fn check(&self) -> Result<()> {
        let mut panels = HashMap::new();
        for (key, site) in &self.panels {
            if let Some(previous) = panels.insert(key, site) {
                let message = format!(
                    "{site} duplicate data-panel={key:?} (first declared on line {})",
                    previous.line
                );
                let (group, _) = key.split_once(':').expect("validated group:key");
                let lines: Vec<_> = self
                    .maps
                    .iter()
                    .filter(|(name, _)| name == group)
                    .map(|(_, line)| line.to_string())
                    .collect();
                if lines.len() > 1 {
                    let lines = lines.join(", ");
                    bail!(
                        r#"{message}. The <lf-map> blocks on lines {lines} share group {group:?}. Give independent maps distinct group="..." values and update their data-panel keys"#
                    );
                }
                bail!(message);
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
