//! The compiler and the Loopback carrier share the page's capability manifest.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::lf::commands::page::images::StampedImage;
use crate::lf::commands::write::Write;
use loopflow_model::contract::SteerTarget;
use loopflow_model::id::WorkId;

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
    #[serde(default)]
    pub(crate) images: Vec<StampedImage>,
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
        actions.confine();
        Some(actions)
    }

    /// The stamp is the page's own claim: a grant keeps only what addresses the
    /// repository of the directory it names.
    fn confine(&mut self) {
        let repository = repository_work(&self.directory);
        let repository = repository.as_ref();
        self.operations
            .retain(|operation| in_repository(repository, operation));
        self.steer = self
            .steer
            .take()
            .filter(|target| steers_in(repository, target));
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
                sender_session_id: None,
                target,
                delivery: loopflow_storage::steer::SteerDeliveryMode::Immediate,
                work_id: None,
                machine: None,
                ..
            }) if self.steer.as_ref() == Some(target)
        )
    }
}

/// The Work this Machine's plan holds for the checkout's repository.
pub(crate) fn repository_work(directory: &Path) -> Option<WorkId> {
    let repo = loopflow_execution::repository::containing(directory)
        .ok()
        .flatten()?;
    let store = loopflow_execution::store::read_existing_registry()
        .ok()
        .flatten()?;
    let identity = store
        .sqlite
        .repository_identity(&repo.to_string())
        .ok()
        .flatten()?;
    WorkId::parse(identity.id.as_str()).ok()
}

/// A page grants Work operations only for Work in its own repository.
pub(crate) fn in_repository(repository: Option<&WorkId>, operation: &Value) -> bool {
    let named = match operation["kind"].as_str() {
        Some("work.create") => "parent_id",
        Some("work.update") => "work_id",
        _ => return true,
    };
    operation[named]
        .as_str()
        .and_then(|id| WorkId::parse(id).ok())
        .is_some_and(|work| holds_work(repository, &work))
}

fn holds_work(repository: Option<&WorkId>, work: &WorkId) -> bool {
    repository
        .and_then(WorkId::to_repository_id)
        .is_some_and(|repository| {
            crate::lf::commands::work_route::require_peer_work(&repository, work).is_ok()
        })
}

fn steers_in(repository: Option<&WorkId>, target: &SteerTarget) -> bool {
    match target {
        SteerTarget::Work { work_id } => holds_work(repository, work_id),
        SteerTarget::Session { session_id } => {
            let Some(repository) = repository else {
                return false;
            };
            loopflow_execution::store::read_existing_registry()
                .ok()
                .flatten()
                .and_then(|store| {
                    let session = store.sqlite.session(session_id.as_str()).ok().flatten()?;
                    store
                        .sqlite
                        .repository_identity(&session.repo?)
                        .ok()
                        .flatten()
                })
                .is_some_and(|identity| identity.id.as_str() == repository.as_str())
        }
        _ => false,
    }
}

/// A review page may file and steer Work and edit memory, nothing else; the
/// browser carrier never grants Session operations. Recheck even a hand-written
/// stamp: a steer goes to the page's own target, and an operation that names a
/// directory names the page's. Repository containment of IDs is checked by
/// `in_repository`, both at build and at grant.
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
            sender_session_id: None,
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

    #[test]
    fn neither_the_dock_nor_a_stamped_action_can_exclude_a_session() {
        use crate::lf::commands::write::Write;
        use crate::server::wire::Operation;
        let target = loopflow_model::contract::SteerTarget::Work {
            work_id: loopflow_model::id::WorkId::parse("task_00000000000040008000000000000001")
                .unwrap(),
        };
        let mut page = PageActions {
            directory: PathBuf::from("/nowhere"),
            work: WorkStamp::Repository,
            steer: Some(target.clone()),
            operations: Vec::new(),
            images: Vec::new(),
        };
        let send = |sender_session_id| {
            Operation::Write(Write::SteerSend {
                target: target.clone(),
                body: "Review".into(),
                delivery: loopflow_storage::steer::SteerDeliveryMode::Immediate,
                sender_session_id,
                work_id: None,
                machine: None,
            })
        };
        assert!(page.allows(&send(None)));
        let forged = send(Some("reader".into()));
        page.operations.push(serde_json::to_value(&forged).unwrap());
        assert!(!page.allows(&forged));
    }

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
                images: Vec::new(),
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
