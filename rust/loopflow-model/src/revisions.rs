use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

/// One counter per kind of displayed change. Equal revisions mean nothing a
/// workspace surface reads from that domain was committed in between.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct StoreRevisions {
    pub planning: i64,
    pub sessions: i64,
    pub graphs: i64,
    pub runs: i64,
    pub processes: i64,
    /// Session history and turns in `history.db`. Moves at every turn's
    /// start and end; only a read that names `history.*` waits on it.
    pub history: i64,
}

/// A reading carries the revisions it saw in its snapshot. A write answers
/// with the planning revision that Work readings need to reach.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(transparent)]
pub struct Revisions(pub BTreeMap<String, i64>);

impl Revisions {
    /// The domain shared by MachineState and WorkList.
    pub const PLANNING: &str = "planning";

    pub fn planning(revision: i64) -> Self {
        Self(BTreeMap::from([(Self::PLANNING.to_owned(), revision)]))
    }

    /// Older owners and remembered answers may include unrelated domains.
    pub fn into_fence(mut self) -> Option<Self> {
        self.0.retain(|domain, _| domain == Self::PLANNING);
        (!self.0.is_empty()).then_some(self)
    }

    /// The wake test's fixed domains; a domain not yet created reads 0.
    pub fn to_store_revisions(&self) -> StoreRevisions {
        let domain = |name: &str| self.0.get(name).copied().unwrap_or(0);
        StoreRevisions {
            planning: domain(Self::PLANNING),
            sessions: domain("sessions"),
            graphs: domain("graphs"),
            runs: domain("runs"),
            processes: domain("processes"),
            history: domain("history"),
        }
    }
}
