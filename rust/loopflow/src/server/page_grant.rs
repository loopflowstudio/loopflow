//! The compiler and the Loopback carrier share the page's capability manifest.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::lf::commands::write::Write;
use loopflow_model::contract::SteerTarget;

use super::wire::Operation;

pub(crate) const CREATION_ID_SENTINEL: &str = "__LF_CREATION_ID__";

#[derive(Debug, Serialize, Deserialize)]
pub(crate) struct PageActions {
    pub(crate) directory: PathBuf,
    pub(crate) work: WorkStamp,
    /// Whom the page's dock steers: this one target and no other.
    #[serde(deserialize_with = "Option::deserialize")]
    pub(crate) steer: Option<SteerTarget>,
    #[serde(default)]
    pub(crate) operations: Vec<Value>,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub(crate) enum WorkStamp {
    Task { issue: String },
    Wave { wave: String },
    Session { session: String },
    Repository,
}

impl PageActions {
    pub(super) fn from_html(bytes: &[u8]) -> Option<Self> {
        use scraper::{ElementRef, Html, Selector};
        let html = Html::parse_document(std::str::from_utf8(bytes).ok()?);
        let selector = Selector::parse("#lf-page").expect("static page stamp selector");
        let mut stamps = html.select(&selector).filter(|element| {
            !element
                .ancestors()
                .filter_map(ElementRef::wrap)
                .any(|ancestor| ancestor.value().name() == "template")
        });
        let stamp = stamps.next()?;
        if stamps.next().is_some()
            || stamp.value().name() != "script"
            || stamp.attr("type") != Some("application/json")
        {
            return None;
        }
        let mut actions: Self = serde_json::from_str(&stamp.text().collect::<String>()).ok()?;
        if !actions.directory.is_absolute() {
            return None;
        }
        actions.operations = std::mem::take(&mut actions.operations)
            .into_iter()
            .filter_map(|value| {
                let operation = serde_json::from_value(value).ok()?;
                declared(&actions.directory, actions.steer.as_ref(), &operation)
            })
            .collect();
        Some(actions)
    }

    pub(super) fn allows(&self, operation: &Operation) -> bool {
        if self.allows_dock(operation) {
            return true;
        }
        let Some(requested) = declared(&self.directory, self.steer.as_ref(), operation) else {
            return false;
        };
        self.operations.iter().any(|entry| {
            let (Some(entry), Some(requested)) = (entry.as_object(), requested.as_object()) else {
                return false;
            };
            entry.len() == requested.len()
                && entry.iter().all(|(key, value)| {
                    requested.get(key).is_some_and(|field| {
                        field == value
                            || (key == "creation_id"
                                && value == CREATION_ID_SENTINEL
                                && field.as_str().is_some_and(|id| !id.is_empty()))
                    })
                })
        })
    }

    fn allows_dock(&self, operation: &Operation) -> bool {
        matches!(
            operation,
            Operation::Write(Write::SteerSend {
                target,
                delivery: loopflow_storage::steer::SteerDeliveryMode::Immediate,
                work_id: None,
                machine: None,
                ..
            }) if self.steer.as_ref() == Some(target)
        )
    }
}

/// A review page may file and steer Work and edit memory, nothing else; the
/// browser carrier never grants Session operations. Recheck even a hand-written
/// stamp: a steer goes to the page's own target, and an operation that names a
/// directory names the page's. `lf page build` records Work operations only for
/// Work in its repository.
pub(crate) fn declared(
    directory: &Path,
    steer: Option<&SteerTarget>,
    operation: &Operation,
) -> Option<Value> {
    let Operation::Write(change) = operation else {
        return None;
    };
    let value = serde_json::to_value(operation).ok()?;
    let allowed = match change {
        Write::WorkCreate {
            run: false,
            session_id: None,
            ..
        }
        | Write::WorkUpdate { .. } => true,
        Write::SteerSend {
            target,
            work_id: None,
            machine: None,
            ..
        } => steer == Some(target),
        Write::MemoryAdd { .. }
        | Write::MemoryEdit { .. }
        | Write::MemoryPromote { .. }
        | Write::MemoryRetire { .. } => {
            value["directory"].as_str().map(Path::new) == Some(directory)
        }
        _ => false,
    };
    allowed.then_some(value)
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use super::{PageActions, WorkStamp};
    use crate::server::wire::ClientMessage;

    /// A review page's browser carrier reaches only what the page stamps, and
    /// stamping an operation outside the grantable few grants nothing.
    #[test]
    fn a_page_is_granted_nothing_it_did_not_stamp_or_may_not_stamp() {
        let mut grantable = std::collections::BTreeSet::new();
        for raw in crate::server::schema::REQUESTS {
            let ClientMessage::Request { operation, .. } = serde_json::from_str(raw).unwrap()
            else {
                continue;
            };
            let value = serde_json::to_value(&operation).unwrap();
            let page = |operations| PageActions {
                directory: PathBuf::from(value["directory"].as_str().unwrap_or("/nowhere")),
                work: WorkStamp::Repository,
                steer: None,
                operations,
            };
            assert!(!page(Vec::new()).allows(&operation), "unstamped: {value}");
            if page(vec![value.clone()]).allows(&operation) {
                grantable.insert(value["kind"].as_str().unwrap().to_owned());
            }
        }
        assert_eq!(
            grantable.into_iter().collect::<Vec<_>>(),
            [
                "memory.add",
                "memory.edit",
                "memory.promote",
                "memory.retire",
                "work.create",
                "work.update",
            ]
        );
    }
}
