//! What the Machine knows about delivery when it answers a steer.

use std::borrow::Cow;
use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::ops::recovery::start_failure_reason;
use crate::steer::{self, IdleReach};
use crate::transport::registry::{CycleReadiness, Registry};
use loopflow_model::durable::MachineRef;
use loopflow_model::id::{LfSessionId, SteerId};
use loopflow_storage::sqlite::SqliteStore;
use loopflow_storage::steer::{SessionSteerPage, SteerRecipient};

/// Where the steer has been saved so far.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum SteerReached {
    Owner,
    Shared,
    Here,
}

#[derive(Debug, Serialize, Deserialize, schemars::JsonSchema)]
pub struct SteerDelivery {
    pub reached: SteerReached,
    #[serde(deserialize_with = "Option::deserialize")]
    pub runs_on: Option<MachineRef>,
    pub sentence: String,
    pub sessions: Vec<SessionDelivery>,
}

#[derive(Debug, Serialize, Deserialize, schemars::JsonSchema)]
pub struct SteerReceipt {
    /// The Task's identifier, when a steer was sent to a Task.
    #[serde(deserialize_with = "Option::deserialize")]
    pub identifier: Option<String>,
    pub steer_id: SteerId,
    pub delivery: SteerDelivery,
}

#[derive(Debug, Serialize, Deserialize, schemars::JsonSchema)]
pub struct SessionDelivery {
    pub session: LfSessionId,
    pub sentence: String,
}

/// What the machine answering the steer can see about its readers.
#[derive(Debug, Serialize, Deserialize, schemars::JsonSchema)]
pub struct SteerReaders {
    pub sessions: Vec<SessionDelivery>,
    #[serde(deserialize_with = "Option::deserialize")]
    pub summary: Option<String>,
}

/// The wake facilities of the Machine answering the write.
#[derive(Debug, Clone, Copy)]
pub enum SteerDeliveryContext<'a> {
    Offline,
    Server(Option<&'a Registry>),
}

impl SteerDelivery {
    pub fn saved(steer: &SteerId, otherwise: &str, readers: anyhow::Result<SteerReaders>) -> Self {
        // Saving succeeded. A failed reading cannot turn it into a refused write.
        let (sessions, next) = match readers {
            Ok(readers) => (
                readers.sessions,
                readers.summary.unwrap_or_else(|| otherwise.to_owned()),
            ),
            Err(error) => {
                tracing::warn!(%steer, %error, "saved steer delivery unread");
                (Vec::new(), "delivery status is unavailable".to_owned())
            }
        };
        Self {
            reached: SteerReached::Owner,
            runs_on: None,
            sentence: format!("Saved {steer} · {next}"),
            sessions,
        }
    }
}

impl SteerDeliveryContext<'_> {
    pub fn read(
        self,
        store: &SqliteStore,
        steer: &SteerId,
    ) -> loopflow_storage::StoreResult<SteerReaders> {
        let readers = store.steer_recipients(steer)?;
        let mut counts = BTreeMap::new();
        let mut sessions = Vec::with_capacity(readers.len());
        for reader in readers {
            let state = self.state(store, &reader)?;
            *counts.entry(state.summary()).or_insert(0) += 1;
            sessions.push(SessionDelivery {
                sentence: format!("{} {}", reader.session, state.sentence()),
                session: reader.session,
            });
        }
        let summary = match sessions.len() {
            0 => None,
            1 | 2 => Some(
                sessions
                    .iter()
                    .map(|reader| reader.sentence.as_str())
                    .collect::<Vec<_>>()
                    .join(" · "),
            ),
            total => Some(format!(
                "{total} Sessions: {}",
                counts
                    .into_iter()
                    .map(|(state, count)| format!("{count} {state}"))
                    .collect::<Vec<_>>()
                    .join(", ")
            )),
        };
        Ok(SteerReaders { sessions, summary })
    }

    /// Read a page and explain the pending input even when it is off this page.
    pub fn page(
        self,
        store: &SqliteStore,
        session: &LfSessionId,
        after: i64,
        limit: usize,
    ) -> loopflow_storage::StoreResult<SessionSteerPage> {
        let mut page = store.session_steers(session.as_str(), after, limit)?;
        if page.pending > 0 {
            let reader = store.session_steer_waiter(session.as_str())?;
            page.waiting = Some(self.state(store, &reader)?.sentence().into_owned());
        }
        Ok(page)
    }

    fn state<'a>(
        self,
        store: &SqliteStore,
        reader: &'a SteerRecipient,
    ) -> loopflow_storage::StoreResult<Delivery<'a>> {
        if reader.delivered {
            return Ok(Delivery::Delivered);
        }
        if reader.claimed {
            return Ok(Delivery::Claimed);
        }

        if reader.interactive && reader.idle {
            if let Some(idle) = steer::idle_conversations(store, Some(reader.session.as_str()))?
                .into_iter()
                .next()
            {
                let delivery = self.idle_delivery(&idle, reader.named);
                return Ok(match delivery {
                    Delivery::Wake | Delivery::ChatWake | Delivery::NeedsReopen => reader
                        .start_failure
                        .as_deref()
                        .map_or(delivery, Delivery::StartFailed),
                    _ => delivery,
                });
            }
        }

        Ok(if steer::is_live(reader.identity) {
            if reader.interactive && reader.idle {
                if reader.chat && !reader.named {
                    Delivery::NextChatTurn
                } else {
                    reader
                        .start_failure
                        .as_deref()
                        .map_or(Delivery::NeedsReopen, Delivery::StartFailed)
                }
            } else {
                Delivery::NextToolOrTurn
            }
        } else if reader.interactive && reader.named {
            match (self, reader.start_failure.as_deref()) {
                (Self::Server(Some(_)), _) if reader.queued_start => Delivery::Start,
                (_, Some(failure)) => Delivery::StartFailed(failure),
                (Self::Server(Some(_)), None) => Delivery::Start,
                (Self::Server(None), None) => Delivery::NextOpen,
                (Self::Offline, None) => Delivery::ServerOffline,
            }
        } else if reader.finished_batch {
            Delivery::FinishedBatch
        } else {
            Delivery::NextOpen
        })
    }

    fn idle_delivery(self, idle: &steer::IdleConversation, named: bool) -> Delivery<'static> {
        if !idle.wakes_for(named) {
            return Delivery::NextChatTurn;
        }
        let Self::Server(terminals) = self else {
            return Delivery::ServerOffline;
        };
        if let IdleReach::Terminal(terminal) = &idle.reach {
            let readiness =
                terminals.and_then(|registry| registry.cycle_readiness(terminal, idle.pid).ok());
            return match readiness {
                Some(CycleReadiness::Ready) => Delivery::Wake,
                Some(CycleReadiness::Cycling) => Delivery::Claimed,
                Some(CycleReadiness::Draft) => Delivery::Draft,
                Some(CycleReadiness::Unavailable) | None => Delivery::NeedsReopen,
            };
        }
        if idle.chat {
            Delivery::ChatWake
        } else {
            Delivery::Wake
        }
    }
}

#[derive(Debug, Clone, Copy)]
enum Delivery<'a> {
    Delivered,
    Claimed,
    NextToolOrTurn,
    Wake,
    ChatWake,
    Draft,
    NextChatTurn,
    Start,
    StartFailed(&'a str),
    ServerOffline,
    NeedsReopen,
    FinishedBatch,
    NextOpen,
}

impl Delivery<'_> {
    fn sentence(self) -> Cow<'static, str> {
        match self {
            Self::Delivered => "already received it",
            Self::Claimed => "is picking it up",
            Self::NextToolOrTurn => "will read it after a tool call or on its next turn",
            Self::Wake => "is set to wake",
            Self::ChatWake => "is set to wake in its terminal",
            Self::Draft => "will read it when you submit your draft",
            Self::NextChatTurn => "will read it when you start its next turn",
            Self::Start => "is set to reopen",
            Self::StartFailed(reason) => {
                return format!(
                    "could not start for the steer ({})",
                    start_failure_reason(reason)
                )
                .into();
            }
            Self::ServerOffline => "will wake when the Machine server runs",
            Self::NeedsReopen => "is idle and needs to be reopened to wake on its own",
            Self::FinishedBatch => "is a finished batch with no reader for this steer",
            Self::NextOpen => "will read it the next time it runs",
        }
        .into()
    }

    fn summary(self) -> &'static str {
        match self {
            Self::Delivered => "received it",
            Self::Claimed => "picking it up",
            Self::NextToolOrTurn => "will read it after a tool call or on their next turn",
            Self::Wake => "set to wake",
            Self::ChatWake => "set to wake in their terminals",
            Self::Draft => "waiting for you to submit a draft",
            Self::NextChatTurn => "waiting for you to start their next turn",
            Self::Start => "set to reopen",
            Self::StartFailed(_) => "could not start",
            Self::ServerOffline => "waiting for the Machine server",
            Self::NeedsReopen => "need to be reopened to wake on their own",
            Self::FinishedBatch => "finished batches with no reader",
            Self::NextOpen => "will read it the next time they run",
        }
    }
}
