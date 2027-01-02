//! Errors from saved data and atomic storage commands.

use loopflow_model::durable::{OwnershipEntryId, TaskOwner};
use loopflow_model::id::WorkId;

/// Why a claim does not stand in the ownership log available here.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum ClaimRejection {
    Lost,
    /// Unsettled until the missing ancestor arrives.
    MissingAncestry {
        missing: OwnershipEntryId,
    },
}

fn move_refusal(holder: Option<&TaskOwner>, why: Option<&ClaimRejection>) -> String {
    let name = holder.map_or_else(|| "Nobody".to_owned(), ToString::to_string);
    match why {
        Some(ClaimRejection::MissingAncestry { missing }) => format!(
            ": this Machine has not received ownership entry {missing}, which the move builds on. \
             {name} holds it now. Nothing changed here. The move can arrive once this Machine's plan has that history."
        ),
        Some(ClaimRejection::Lost) => {
            let first = if holder.is_some() {
                format!("{name} claimed it first.")
            } else {
                "Another Machine claimed it first. Nobody holds it now.".to_owned()
            };
            format!(": {first} Nothing changed here. Running the move again cannot arrive.")
        }
        None => format!(". {name} holds it now. Nothing changed here."),
    }
}

#[derive(Debug, thiserror::Error)]
pub enum StoreError {
    #[error(transparent)]
    Planning(#[from] crate::planning::LinearBindingError),
    #[error(transparent)]
    TaskData(#[from] crate::work::task::TaskDataError),
    #[error(transparent)]
    Pool(#[from] crate::rental::PoolRefusal),
    #[error("sqlite error: {0}")]
    Sqlite(#[from] rusqlite::Error),
    #[error("serialization error: {0}")]
    Serde(#[from] serde_json::Error),
    #[error("not found")]
    NotFound,
    /// A compare-and-swap named a revision that is no longer current.
    #[error("{0}")]
    Stale(String),
    #[error("{0}")]
    OpenChildren(String),
    #[error("{address} belongs to earlier ID {repository}. Run `lf repo --bind {repository}` to work on it here.")]
    EarlierPlan {
        address: String,
        repository: loopflow_model::durable::RepositoryId,
    },
    #[error("invalid data: {0}")]
    InvalidData(String),
    #[error("invalid data: this Loopflow database requires a build that knows migration `{floor}` {detail}")]
    ReaderFloorUnmet { floor: String, detail: String },
    #[error("stored credential is unreadable: {0}")]
    ProviderTokenRead(#[source] crate::token_crypto::TokenCryptoError),
    #[error("this store's plan is at protocol v{store}; this lf speaks v{build}; {}",
        if store > build { "upgrade this Machine" } else { "migrate this store" }
    )]
    PlanEpochMismatch { store: u32, build: u32 },
    #[error("competing planning {effect} receipts")]
    PlanningReceiptConflict { effect: &'static str },
    #[error("{identifier} is held by {holder}; run `lf work claim {identifier}` to take it over")]
    TaskHeld {
        identifier: String,
        holder: Box<loopflow_model::durable::TaskOwner>,
    },
    #[error("Task {task}'s move did not arrive{}", move_refusal(.holder.as_deref(), .why.as_ref()))]
    MoveRefused {
        task: WorkId,
        holder: Option<Box<TaskOwner>>,
        why: Option<ClaimRejection>,
    },
    #[error("invalid control authority: {0}")]
    InvalidAuthority(String),
}

pub type StoreResult<T> = Result<T, StoreError>;

impl From<loopflow_model::id::IdError> for StoreError {
    fn from(error: loopflow_model::id::IdError) -> Self {
        Self::InvalidData(error.to_string())
    }
}
