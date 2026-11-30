//! What the Machine knows about delivery when it answers a steer.

use serde::{Deserialize, Serialize};

use crate::steer::{self, IdleReach};
use crate::transport::registry::{CycleReadiness, Registry};
use loopflow_model::durable::MachineRef;
use loopflow_model::id::{LfSessionId, SteerId};
use loopflow_storage::sqlite::SqliteStore;
use loopflow_storage::steer::SteerRecipient;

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

/// The wake facilities of the Machine answering the write.
#[derive(Debug, Clone, Copy)]
pub enum SteerDeliveryContext<'a> {
    Offline,
    Server(Option<&'a Registry>),
}

impl SteerDelivery {
    pub fn saved(
        steer: &SteerId,
        otherwise: &str,
        sessions: anyhow::Result<Vec<SessionDelivery>>,
    ) -> Self {
        // Saving succeeded. A failed reading cannot turn it into a refused write.
        let (sessions, next) = match sessions {
            Ok(sessions) if sessions.is_empty() => (sessions, otherwise.to_owned()),
            Ok(sessions) => {
                let next = sessions
                    .iter()
                    .map(|r| r.sentence.as_str())
                    .collect::<Vec<_>>()
                    .join(" · ");
                (sessions, next)
            }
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
    ) -> loopflow_storage::StoreResult<Vec<SessionDelivery>> {
        store
            .steer_recipients(steer)?
            .into_iter()
            .map(|reader| {
                let state = self.state(store, &reader)?;
                let session = reader.session;
                Ok(SessionDelivery {
                    sentence: format!("{session} {}", state.sentence()),
                    session,
                })
            })
            .collect()
    }

    fn state(
        self,
        store: &SqliteStore,
        reader: &SteerRecipient,
    ) -> loopflow_storage::StoreResult<Delivery> {
        if reader.delivered {
            return Ok(Delivery::Delivered);
        }
        if reader.claimed {
            return Ok(Delivery::Claimed);
        }

        if let Some(idle) = idle(store, &reader.session)? {
            return Ok(self.idle_delivery(&idle, reader.named));
        }

        Ok(if steer::is_live(reader.identity) {
            Delivery::Boundary
        } else if reader.interactive && reader.named {
            match self {
                Self::Server(Some(_)) => Delivery::Start,
                Self::Server(None) => Delivery::NextOpen,
                Self::Offline => Delivery::ServerOffline,
            }
        } else {
            Delivery::NextOpen
        })
    }

    fn idle_delivery(self, idle: &steer::IdleConversation, named: bool) -> Delivery {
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
                Some(CycleReadiness::Draft) => Delivery::Draft,
                _ => Delivery::Boundary,
            };
        }
        if idle.chat {
            Delivery::ChatWake
        } else {
            Delivery::Wake
        }
    }

    /// The current reason a Session's pending steers are held for a draft.
    pub fn draft_wait(
        self,
        store: &SqliteStore,
        session: &LfSessionId,
    ) -> loopflow_storage::StoreResult<Option<&'static str>> {
        Ok(match idle(store, session)? {
            Some(idle)
                if matches!(self.idle_delivery(&idle, false), Delivery::Draft)
                    && store.has_undelivered_steers(session.as_str())? =>
            {
                Some("unsent draft, waits for the next submit")
            }
            _ => None,
        })
    }
}

fn idle(
    store: &SqliteStore,
    session: &LfSessionId,
) -> loopflow_storage::StoreResult<Option<steer::IdleConversation>> {
    Ok(steer::idle_conversations(store, Some(session.as_str()))?
        .into_iter()
        .next())
}

#[derive(Debug, Clone, Copy)]
enum Delivery {
    Delivered,
    Claimed,
    Boundary,
    Wake,
    ChatWake,
    Draft,
    NextChatTurn,
    Start,
    ServerOffline,
    NextOpen,
}

impl Delivery {
    fn sentence(self) -> &'static str {
        match self {
            Self::Delivered => "has a recorded delivery",
            Self::Claimed => "has a steer claimed for delivery",
            Self::Boundary => "reads it at its next provider boundary",
            Self::Wake => "is idle and queued to wake",
            Self::ChatWake => "is an idle chat queued to wake in its terminal",
            Self::Draft => "has an unsent draft and reads it on the next submit",
            Self::NextChatTurn => "is an idle chat and reads it on the next turn",
            Self::Start => "is stopped and queued to start",
            Self::ServerOffline => "is waiting for the Machine server to run",
            Self::NextOpen => "reads it the next time it runs",
        }
    }
}
