//! The compiler and the Loopback carrier share the page's capability manifest.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::lf::commands::write::Write;

use super::wire::{MeasuredOperation, Operation, ServerOperation};

pub(crate) const REQUEST_ID_SENTINEL: &str = "__LF_REQUEST_ID__";

#[derive(Debug, Serialize, Deserialize)]
pub(crate) struct PageActions {
    pub(crate) directory: PathBuf,
    pub(crate) work: WorkStamp,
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
                declared(&actions.directory, &operation)
            })
            .collect();
        Some(actions)
    }

    pub(super) fn allows(&self, operation: &Operation) -> bool {
        if self.allows_dock(operation) {
            return true;
        }
        let Some(requested) = declared(&self.directory, operation) else {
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
                            || (key == "request_id"
                                && value == REQUEST_ID_SENTINEL
                                && field.as_str().is_some_and(|id| !id.is_empty()))
                    })
                })
        })
    }

    fn allows_dock(&self, operation: &Operation) -> bool {
        match operation {
            Operation::Write(Write::TaskSteer {
                directory, issue, ..
            }) => {
                directory == &self.directory
                    && matches!(&self.work, WorkStamp::Task { issue: target } if issue == target)
            }
            Operation::Write(Write::SessionSteer {
                directory,
                session,
                wave,
                work: None,
                machine: None,
                delivery: loopflow_storage::steer::SteerDeliveryMode::Immediate,
                ..
            }) => {
                directory == &self.directory
                    && match &self.work {
                        WorkStamp::Task { .. } => false,
                        WorkStamp::Wave { wave: target } => {
                            session.is_none() && wave.as_ref() == Some(target)
                        }
                        WorkStamp::Session { session: target } => {
                            session.as_ref() == Some(target) && wave.is_none()
                        }
                        WorkStamp::Repository => session.is_none() && wave.is_none(),
                    }
            }
            _ => false,
        }
    }
}

/// A review page may file and steer Work and edit memory, nothing else. Native
/// clients still read the stamped Session operations; the browser carrier never
/// grants them. Recheck even a hand-written stamp.
pub(crate) fn declared(directory: &Path, operation: &Operation) -> Option<Value> {
    match operation {
        Operation::Server(
            ServerOperation::SessionDraftSet { .. }
            | ServerOperation::SessionDraftClaim { .. }
            | ServerOperation::SessionReadingHandoff { .. }
            | ServerOperation::SteerPreview { .. }
            | ServerOperation::SessionGet { .. }
            | ServerOperation::SessionSteers { .. },
        ) => {}
        Operation::Server(_)
        | Operation::Read(_)
        | Operation::Measured(MeasuredOperation::Read { .. }) => {
            return None;
        }
        Operation::Write(change) | Operation::Measured(MeasuredOperation::Write { change }) => {
            if !reviewable(change) {
                return None;
            }
        }
    }
    let value = serde_json::to_value(operation).ok()?;
    let scoped = match operation {
        Operation::Measured(super::wire::MeasuredOperation::Read { .. }) => &value["query"],
        Operation::Measured(super::wire::MeasuredOperation::Write { .. }) => &value["change"],
        _ => &value,
    };
    if scoped["directory"]
        .as_str()
        .is_some_and(|path| Path::new(path) != directory)
    {
        return None;
    }
    Some(value)
}

fn reviewable(change: &Write) -> bool {
    match change {
        Write::TaskCreate { .. }
        | Write::TaskUpdate { .. }
        | Write::TaskSteer { .. }
        | Write::TaskReport { .. }
        | Write::SessionSteer { .. }
        | Write::MemoryAdd { .. }
        | Write::MemoryEdit { .. }
        | Write::MemoryPromote { .. }
        | Write::MemoryRetire { .. } => true,
        _ => false,
    }
}
