use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

/// One counter per kind of displayed change. Equal revisions mean nothing a
/// workspace surface reads from that domain was committed in between.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct StoreRevisions {
    pub planning: i64,
    pub sessions: i64,
    pub graphs: i64,
    pub processes: i64,
    /// Session history and turns in `history.db`. Moves at every turn's
    /// start and end; only a read that names `history.*` waits on it.
    pub history: i64,
}

/// Every domain's revision, by name, as clients see them: a write's answer
/// carries the domains it advanced, a reading the domains it was read at. A
/// domain added to `store_revisions` appears here without a type change.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(transparent)]
pub struct Revisions(pub BTreeMap<String, i64>);

impl Revisions {
    /// The domains `self` advanced past `before`, at their value in `self`.
    pub fn advanced_since(&self, before: &Self) -> Self {
        Self(
            self.0
                .iter()
                .filter(|(domain, revision)| before.0.get(*domain) < Some(revision))
                .map(|(domain, revision)| (domain.clone(), *revision))
                .collect(),
        )
    }

    /// The wake test's fixed domains; a domain not yet created reads 0.
    pub fn to_store_revisions(&self) -> StoreRevisions {
        let domain = |name: &str| self.0.get(name).copied().unwrap_or(0);
        StoreRevisions {
            planning: domain("planning"),
            sessions: domain("sessions"),
            graphs: domain("graphs"),
            processes: domain("processes"),
            history: domain("history"),
        }
    }
}
