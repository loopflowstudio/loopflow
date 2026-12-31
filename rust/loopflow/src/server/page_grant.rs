//! The compiler and the Loopback carrier share the page's capability manifest.

use std::path::Path;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::lf::commands::write::Write;
use loopflow_execution::git::scratch::images::StampedImage;
use loopflow_model::contract::SteerTarget;
use loopflow_model::durable::RepositoryId;
use loopflow_model::id::WorkId;

use super::wire::Operation;

pub(crate) const CREATION_ID_SENTINEL: &str = "__LF_CREATION_ID__";

#[derive(Debug, Serialize, Deserialize)]
pub(crate) struct PageActions {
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
    pub(super) fn from_html(bytes: &[u8], root: &Path) -> Option<Self> {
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
        let repository = checkout_repository(root);
        actions.steer = actions
            .steer
            .filter(|target| steers_in(repository.as_ref(), target));
        actions.operations = actions
            .operations
            .into_iter()
            .filter_map(|value| {
                let operation = serde_json::from_value(value).ok()?;
                granted(repository.as_ref(), actions.steer.as_ref(), &operation)
            })
            .collect();
        Some(actions)
    }

    pub(super) fn allows(&self, operation: &Operation) -> bool {
        if self.allows_dock(operation) {
            return true;
        }
        if declared(self.steer.as_ref(), operation).is_none() {
            return false;
        }
        let Ok(requested) = serde_json::to_value(operation) else {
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

/// The selected repository of a Git checkout, including linked worktrees.
pub(crate) fn checkout_repository(root: &Path) -> Option<RepositoryId> {
    let repo = loopflow_execution::repository::discover(root).ok()?;
    let store = loopflow_execution::store::read_existing_registry()
        .ok()
        .flatten()?;
    store.sqlite.repository_id(&repo.to_string()).ok()?
}

fn holds_work(repository: Option<&RepositoryId>, work: &WorkId) -> bool {
    repository
        .is_some_and(|id| crate::lf::commands::work_route::require_peer_work(id, work).is_ok())
}

fn steers_in(repository: Option<&RepositoryId>, target: &SteerTarget) -> bool {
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
                    store.sqlite.repository_id(&session.repo?).ok().flatten()
                })
                .as_ref()
                == Some(repository)
        }
        _ => false,
    }
}

/// Check repository membership when compiling or loading a stamp. Matching a
/// request against those grants needs no store access.
pub(crate) fn granted(
    repository: Option<&RepositoryId>,
    steer: Option<&SteerTarget>,
    operation: &Operation,
) -> Option<Value> {
    let allowed = match declared(steer, operation)? {
        PageTarget::Work(work) => holds_work(repository, work),
        PageTarget::Memory(id) => Some(id) == repository,
        PageTarget::Dock => true,
    };
    if !allowed {
        return None;
    }
    serde_json::to_value(operation).ok()
}

enum PageTarget<'a> {
    Work(&'a WorkId),
    Memory(&'a RepositoryId),
    Dock,
}

fn declared<'a>(steer: Option<&SteerTarget>, operation: &'a Operation) -> Option<PageTarget<'a>> {
    let Operation::Write(change) = operation else {
        return None;
    };
    match change {
        Write::WorkCreate {
            parent_id,
            run: false,
            session_id: None,
            ..
        } => Some(PageTarget::Work(parent_id)),
        Write::WorkUpdate { work_id, .. } => Some(PageTarget::Work(work_id)),
        Write::SteerSend {
            sender_session_id: None,
            target,
            work_id: None,
            machine: None,
            ..
        } if steer == Some(target) => Some(PageTarget::Dock),
        _ => change.memory_repository().map(PageTarget::Memory),
    }
}

#[cfg(test)]
mod tests {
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
                work: WorkStamp::Repository,
                steer: None,
                operations,
                images: Vec::new(),
            };
            assert!(!page(Vec::new()).allows(&operation), "unstamped: {value}");
            if page(vec![value.clone()]).allows(&operation) {
                let kind = value["kind"].as_str().unwrap();
                grantable.insert(kind.to_owned());
                if kind.starts_with("memory.") {
                    let repo = serde_json::from_value(value["repository"].clone()).unwrap();
                    let other = super::RepositoryId::new();
                    assert_eq!(super::granted(Some(&repo), None, &operation), Some(value));
                    assert!(super::granted(Some(&other), None, &operation).is_none());
                    assert!(super::granted(None, None, &operation).is_none());
                }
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
