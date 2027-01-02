//! Errors from saved data and atomic storage commands.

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
    #[error("invalid control authority: {0}")]
    InvalidAuthority(String),
}

pub type StoreResult<T> = Result<T, StoreError>;

impl From<loopflow_model::id::IdError> for StoreError {
    fn from(error: loopflow_model::id::IdError) -> Self {
        Self::InvalidData(error.to_string())
    }
}
