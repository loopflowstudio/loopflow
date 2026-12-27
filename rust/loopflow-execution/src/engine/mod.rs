//! The operations both adapters reach. An operation is a function with a typed
//! input, a typed result and an [`Error`] that names the code clients branch
//! on. The CLI parses argv into the input and prints the result; the server
//! decodes a request into the same input and sends the result as `response`.
//! Nothing here reads argv, writes to stdout or knows a socket.
//!
//! The engine sits at the crate root beside its two adapters, `lf` and
//! `server`, because both depend on it and it depends on neither's framing.
//! `ops` keeps the domain functions; an operation composes them into the unit
//! a client names (`task.run`), one module per namespace.

pub mod checkout;
pub mod config;
pub mod creation;
pub mod graph;
pub mod launch;
pub mod pr;
pub mod repo;
pub mod select;
pub mod session;
pub mod skill;
pub mod steer;
pub mod task;

use serde::{Deserialize, Serialize};

/// What an operation returns.
pub type Result<T> = std::result::Result<T, Error>;

/// The progress a served operation reports: status and warnings go to the
/// request's diagnostics, and nothing can confirm, so a step that needs a
/// person's yes is refused unless the input already says so (`force`).
#[derive(Debug, Clone, Copy, Default)]
pub struct Diagnostics;

impl crate::ops::Progress for Diagnostics {
    fn status(&self, msg: &str) {
        crate::journal::request::diagnostic(format_args!("{msg}"));
    }

    fn error(&self, msg: &str) {
        crate::journal::request::diagnostic(format_args!("{msg}"));
    }

    fn confirm(&self, _msg: &str) -> bool {
        false
    }
}

/// What a client can branch on. Nothing ran for any code but `outcome_unknown`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ErrorCode {
    /// No protocol revision in common; `data` names the side to update.
    Incompatible,
    /// The message or request is malformed or its arguments are refused.
    Invalid,
    /// The named Task, Session, owner or subscription does not exist; `data` names it.
    NotFound,
    /// The request contradicts current state: a reused id or a stale revision.
    Conflict,
    /// A dependency is missing or failed: the Machine registry, a watch, a provider.
    Unavailable,
    /// The operation may have taken effect; inspect state before retrying.
    OutcomeUnknown,
    /// The server is at capacity or the client fell behind; retry shortly.
    Busy,
}

/// The wire name, so a message reads `outcome_unknown: …` on every client.
impl std::fmt::Display for ErrorCode {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let name = serde_json::to_value(self).expect("an error code serializes as a string");
        f.write_str(name.as_str().expect("an error code serializes as a string"))
    }
}

/// A refused or failed operation. Shared functions return it inside
/// `anyhow::Error` to name their code; the server sends it as an `error`
/// message and the CLI prints its message.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, thiserror::Error)]
#[serde(deny_unknown_fields)]
#[error("{message}")]
pub struct Error {
    pub code: ErrorCode,
    pub message: String,
    /// Structured detail a client can act on, such as the missing resource.
    pub data: Option<serde_json::Value>,
}

impl Error {
    pub fn new(code: ErrorCode, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
            data: None,
        }
    }

    pub fn checkout_missing(
        id: &loopflow_model::durable::RepositoryId,
        record: &loopflow_storage::sqlite::repositories::RepositoryCheckoutRecord,
        found_at: &[String],
    ) -> Self {
        use crate::repository::location::{missing_sentence, removed_sentence};
        let found_at = if record.removed || record.path.is_none() {
            &[]
        } else {
            found_at
        };
        let (standing, action, command) = match record.path.as_deref() {
            Some(path) if record.removed => (removed_sentence(path), "Add repo", "relocate"),
            Some(path) => (
                missing_sentence(path, found_at),
                if found_at.is_empty() {
                    "Locate…"
                } else {
                    "Reconnect"
                },
                "relocate",
            ),
            None => (
                "No checkout of this repository on this Machine.".to_owned(),
                "Add repo",
                "bind",
            ),
        };
        let fix = format!("lf repo --{command} {id}");
        let from = match found_at {
            [] => "the checkout",
            [only] => only,
            _ => "the one to keep",
        };
        let mut message =
            format!("{standing} Choose {action} in Repositories or run `{fix}` from {from}.");
        if let Some(url) = record
            .remote_url
            .as_deref()
            .filter(|_| found_at.is_empty())
            .and_then(|url| shlex::try_quote(url).ok())
        {
            message.push_str(&format!(
                " To clone it, run `git clone {url}` and then `{fix}` from the new checkout."
            ));
        }
        Self::new(ErrorCode::NotFound, message)
            .with(serde_json::json!({"reason":"checkout_missing", "repository_id":id}))
    }

    fn agent_selection() -> Self {
        Self::new(
            ErrorCode::Unavailable,
            crate::error::LoadError::AgentSelection.to_string(),
        )
        .with(serde_json::json!({"reason": "agent_selection"}))
    }

    pub fn is_agent_selection(&self) -> bool {
        self.code == ErrorCode::Unavailable
            && self
                .data
                .as_ref()
                .and_then(|data| data.get("reason"))
                .is_some_and(|reason| reason == "agent_selection")
    }

    pub fn preflight(error: impl Into<anyhow::Error>) -> Self {
        let error = error.into();
        if matches!(
            error.downcast_ref::<crate::error::LoadError>(),
            Some(crate::error::LoadError::AgentSelection)
        ) {
            return Self::agent_selection();
        }
        Self::refused(&error, ErrorCode::Invalid)
    }

    pub(crate) fn conflict(message: impl Into<String>) -> Self {
        Self::new(ErrorCode::Conflict, message)
    }

    pub fn with(mut self, data: serde_json::Value) -> Self {
        self.data = Some(data);
        self
    }

    /// The [`Error`] anywhere in `error`'s chain, including one an
    /// [`OpsError::Refused`](crate::ops::OpsError::Refused) carries.
    fn named(error: &anyhow::Error) -> Option<&Self> {
        use crate::ops::OpsError;
        error.chain().find_map(|cause| {
            cause
                .downcast_ref::<Self>()
                .or_else(|| match cause.downcast_ref() {
                    Some(OpsError::Refused(named)) => Some(named),
                    _ => None,
                })
        })
    }

    /// The [`Error`] a shared function named anywhere in `error`'s chain, else
    /// `otherwise` with the error's text.
    pub fn refused(error: &anyhow::Error, otherwise: ErrorCode) -> Self {
        match Self::named(error) {
            Some(named) => named.clone(),
            None => Self::new(otherwise, error.to_string()),
        }
    }

    /// The code a failed write names, else the one its error's type implies.
    /// A write that failed for another reason may have taken partial effect.
    pub fn written(error: &anyhow::Error) -> Self {
        use crate::store::StoreError;
        if let Some(named) = Self::named(error) {
            return named.clone();
        }
        if let Some(crate::ops::OpsError::TaskNotFound(issue)) =
            error.downcast_ref::<crate::ops::OpsError>()
        {
            return task::missing(issue);
        }
        if let Some(held @ StoreError::TaskHeld { holder, .. }) = error
            .chain()
            .find_map(|cause| cause.downcast_ref::<StoreError>())
        {
            return Self::conflict(held.to_string()).with(serde_json::json!({
                "reason": "held_by_another", "owner": holder
            }));
        }
        let code = error.chain().find_map(|cause| {
            if let Some(store) = cause.downcast_ref::<StoreError>() {
                return match store {
                    StoreError::NotFound => Some(ErrorCode::NotFound),
                    StoreError::Stale(_) => Some(ErrorCode::Conflict),
                    StoreError::InvalidData(_) | StoreError::Serde(_) => Some(ErrorCode::Invalid),
                    _ => None,
                };
            }
            if cause.is::<serde_json::Error>() {
                return Some(ErrorCode::Invalid);
            }
            None
        });
        match code {
            Some(code) => Self::new(code, format!("{error:#}")),
            None => Self::outcome_unknown(error),
        }
    }

    pub fn is_outcome_unknown(error: &anyhow::Error) -> bool {
        Self::named(error).is_some_and(|error| error.code == ErrorCode::OutcomeUnknown)
    }

    /// A nested launch can refuse even though its caller already wrote state.
    fn after_write(self) -> Self {
        if self.code == ErrorCode::OutcomeUnknown {
            self
        } else {
            Self::outcome_unknown(&self.into())
        }
    }

    pub fn outcome_unknown(error: &anyhow::Error) -> Self {
        Self::new(
            ErrorCode::OutcomeUnknown,
            format!("{error:#}; inspect the affected work before retrying"),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::{Error, ErrorCode};
    use crate::ops::OpsError;

    #[test]
    fn missing_agent_is_definite_only_before_writing() {
        let missing = crate::error::LoadError::AgentSelection;
        let refusal = Error::preflight(missing);
        assert!(refusal.is_agent_selection());
        assert!(!Error::new(ErrorCode::Unavailable, "offline").is_agent_selection());
        assert_eq!(refusal.after_write().code, ErrorCode::OutcomeUnknown);
        assert_eq!(
            Error::written(&crate::error::LoadError::AgentSelection.into()).code,
            ErrorCode::OutcomeUnknown
        );
    }

    #[test]
    fn a_refused_write_keeps_its_code_and_words() {
        let refusal = OpsError::Refused(Error::conflict("LOO-12 has 1 open child"));
        let written = Error::written(&anyhow::Error::from(refusal).context("task.complete"));
        assert_eq!(written, Error::conflict("LOO-12 has 1 open child"));
        let failed = Error::written(&OpsError::Message("disk full".into()).into());
        assert_eq!(failed.code, ErrorCode::OutcomeUnknown);
    }
}
