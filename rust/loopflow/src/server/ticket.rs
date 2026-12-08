//! Tickets admit a second connection for what the control connection must not
//! carry: a terminal's bytes, or one message larger than the control limit.
//! A ticket is single use, bound to the admission that requested it, and
//! expires unused, by wall-clock time so host sleep counts toward its lifetime.
//! It grants nothing the control connection did not already have.
use super::outbox::Reservation;
use std::collections::{HashMap, VecDeque};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime};

use base64::Engine as _;
use tokio::sync::mpsc;

use super::wire::{ClientMessage, TICKET_LIFETIME};
use loopflow_execution::engine::Error;
use loopflow_model::durable::Machine;
use loopflow_model::id::TerminalId;

pub(super) type UploadedRequest = Result<ClientMessage, (String, Error)>;

const EXPIRED_LIFETIME: Duration = Duration::from_secs(5 * 60);
const MAX_EXPIRED: usize = 4096;

/// Who a connection was admitted as; a ticket is redeemable by the same party.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Admission {
    /// The Machine's own user over the private socket.
    Local,
    /// Browser control connections never redeem tickets.
    Page,
    /// The owner's other Tailscale device, by node and user.
    Remote { node: String, user: u64 },
}

/// What a ticketed connection carries once admitted.
#[derive(Debug)]
pub(super) enum Purpose {
    /// The viewer protocol of a held terminal, copied byte for byte.
    Terminal(TerminalId),
    /// Another Machine's held terminal: redeeming presents `ticket`, which
    /// that Machine's server issued, and copies its bridge byte for byte.
    RemoteTerminal {
        machine: Machine,
        ticket: String,
        terminal_id: TerminalId,
    },
    /// One server message too large for the control connection.
    Download {
        message: String,
        reservation: Arc<Reservation>,
    },
    /// One client request too large for the control connection; it joins the
    /// issuing session's requests.
    Upload {
        requests: mpsc::Sender<(UploadedRequest, Arc<Reservation>)>,
        bytes: usize,
        reservation: Arc<Reservation>,
    },
}

#[derive(Debug)]
struct Ticket {
    admission: Admission,
    purpose: Purpose,
    expires: SystemTime,
}

#[derive(Debug)]
pub(super) enum RedeemOutcome {
    Admitted {
        purpose: Purpose,
        expires: SystemTime,
    },
    Expired,
    NotFound,
}

#[derive(Debug)]
struct ExpiredTicket {
    admission: Admission,
    until: SystemTime,
}

#[derive(Debug, Default)]
struct Issued {
    active: HashMap<String, Ticket>,
    expired: HashMap<String, ExpiredTicket>,
    order: VecDeque<String>,
}

impl Issued {
    fn remember_expiry(&mut self, key: String, ticket: Ticket, now: SystemTime) {
        let until = ticket.expires + EXPIRED_LIFETIME;
        if until <= now {
            return;
        }
        if self.expired.len() == MAX_EXPIRED {
            let oldest = self
                .order
                .pop_front()
                .expect("expired tickets have an order");
            self.expired.remove(&oldest);
        }
        self.order.push_back(key.clone());
        self.expired.insert(
            key,
            ExpiredTicket {
                admission: ticket.admission,
                until,
            },
        );
    }

    fn expired(&self, key: &str, admission: &Admission, now: SystemTime) -> RedeemOutcome {
        match self.expired.get(key) {
            Some(ticket) if ticket.admission == *admission && ticket.until > now => {
                RedeemOutcome::Expired
            }
            _ => RedeemOutcome::NotFound,
        }
    }

    fn sweep(&mut self, now: SystemTime) {
        self.expired.retain(|_, ticket| ticket.until > now);
        self.order.retain(|key| self.expired.contains_key(key));
        let mut elapsed = Vec::new();
        for (key, ticket) in &self.active {
            if ticket.expires <= now {
                elapsed.push(key.clone());
            }
        }
        for key in elapsed {
            let ticket = self.active.remove(&key).expect("expired active ticket");
            self.remember_expiry(key, ticket, now);
        }
    }
}

/// Active tickets and bounded evidence of their expiry, without their payloads.
#[derive(Debug, Default)]
pub(super) struct Tickets(Mutex<Issued>);

impl Tickets {
    pub(super) fn issue(&self, admission: Admission, purpose: Purpose) -> String {
        self.issue_until(admission, purpose, SystemTime::now() + TICKET_LIFETIME)
    }

    pub(super) fn issue_until(
        &self,
        admission: Admission,
        purpose: Purpose,
        expires: SystemTime,
    ) -> String {
        let ticket = base64::engine::general_purpose::URL_SAFE_NO_PAD
            .encode(uuid::Uuid::new_v4().as_bytes());
        self.0
            .lock()
            .expect("ticket store is never poisoned")
            .active
            .insert(
                ticket.clone(),
                Ticket {
                    admission,
                    purpose,
                    expires,
                },
            );
        ticket
    }

    pub(super) async fn expiring(&self) {
        loop {
            tokio::time::sleep(Duration::from_secs(1)).await;
            self.0
                .lock()
                .expect("ticket store is never poisoned")
                .sweep(SystemTime::now());
        }
    }

    /// Any attempt spends a live terminal ticket; a bulk ticket stays
    /// redeemable by its own device after another's attempt. Only the issuing
    /// admission can tell a recently expired ticket from an unknown ticket.
    pub(super) fn redeem(&self, ticket: &str, admission: &Admission) -> RedeemOutcome {
        let mut issued = self.0.lock().expect("ticket store is never poisoned");
        let now = SystemTime::now();
        let Some(found) = issued.active.remove(ticket) else {
            return issued.expired(ticket, admission, now);
        };
        if found.expires <= now {
            issued.remember_expiry(ticket.to_owned(), found, now);
            return issued.expired(ticket, admission, now);
        }
        if found.admission == *admission {
            return RedeemOutcome::Admitted {
                purpose: found.purpose,
                expires: found.expires,
            };
        }
        if !matches!(
            found.purpose,
            Purpose::Terminal(_) | Purpose::RemoteTerminal { .. }
        ) {
            issued.active.insert(ticket.to_owned(), found);
        }
        RedeemOutcome::NotFound
    }
}

#[cfg(test)]
mod tests {
    use super::{Admission, Purpose, RedeemOutcome, Tickets, EXPIRED_LIFETIME, MAX_EXPIRED};
    use loopflow_model::id::TerminalId;
    use std::time::{Duration, SystemTime};

    fn download(text: &str) -> Purpose {
        let (outbox, _queue) = super::super::outbox::Outbox::new();
        Purpose::Download {
            message: text.into(),
            reservation: outbox.reserve().unwrap(),
        }
    }

    fn terminal() -> Purpose {
        Purpose::Terminal(TerminalId::new())
    }

    fn remote(node: &str, user: u64) -> Admission {
        Admission::Remote {
            node: node.into(),
            user,
        }
    }

    #[test]
    fn a_ticket_opens_one_bridge_for_its_user_within_its_lifetime() {
        let tickets = Tickets::default();
        let phone = remote("phone", 7);
        let ticket = tickets.issue(phone.clone(), terminal());
        assert!(matches!(
            tickets.redeem(&ticket, &phone),
            RedeemOutcome::Admitted {
                purpose: Purpose::Terminal(_),
                ..
            }
        ));
        assert!(
            matches!(tickets.redeem(&ticket, &phone), RedeemOutcome::NotFound),
            "single use"
        );
        assert!(matches!(
            tickets.redeem("unknown", &phone),
            RedeemOutcome::NotFound
        ));
    }

    #[test]
    fn any_foreign_attempt_spends_a_terminal_ticket() {
        let tickets = Tickets::default();
        let phone = remote("phone", 7);
        for (owner, attempt) in [
            (phone.clone(), remote("laptop", 7)),
            (phone.clone(), remote("phone", 8)),
            (phone.clone(), Admission::Local),
            (Admission::Local, phone.clone()),
        ] {
            let ticket = tickets.issue(owner.clone(), terminal());
            assert!(matches!(
                tickets.redeem(&ticket, &attempt),
                RedeemOutcome::NotFound
            ));
            assert!(
                matches!(tickets.redeem(&ticket, &owner), RedeemOutcome::NotFound),
                "{attempt:?} spent a ticket issued to {owner:?}"
            );
        }
    }

    #[test]
    fn a_bulk_ticket_survives_another_devices_attempt() {
        let tickets = Tickets::default();
        let phone = remote("phone", 7);
        let ticket = tickets.issue(phone.clone(), download("body"));
        assert!(matches!(
            tickets.redeem(&ticket, &Admission::Local),
            RedeemOutcome::NotFound
        ));
        assert!(matches!(
            tickets.redeem(&ticket, &remote("laptop", 7)),
            RedeemOutcome::NotFound
        ));
        assert!(matches!(
            tickets.redeem(&ticket, &phone),
            RedeemOutcome::Admitted { purpose: Purpose::Download { message, .. }, .. } if message == "body"
        ));
        assert!(
            matches!(tickets.redeem(&ticket, &phone), RedeemOutcome::NotFound),
            "single use"
        );
    }

    #[test]
    fn protocol_p1_expiry_is_visible_only_to_issuer_before_and_after_sweep() {
        let tickets = Tickets::default();
        let phone = remote("phone", 7);
        let elapsed = SystemTime::now() - Duration::from_secs(1);
        let late = tickets.issue_until(phone.clone(), terminal(), elapsed);
        let swept = tickets.issue_until(phone.clone(), terminal(), elapsed);

        // Even if a foreign attempt discovers the expiry, it learns nothing.
        assert!(matches!(
            tickets.redeem(&late, &Admission::Local),
            RedeemOutcome::NotFound
        ));
        assert!(matches!(
            tickets.redeem(&late, &phone),
            RedeemOutcome::Expired
        ));
        tickets.0.lock().unwrap().sweep(SystemTime::now());
        assert!(matches!(
            tickets.redeem(&swept, &phone),
            RedeemOutcome::Expired
        ));
        assert!(matches!(
            tickets.redeem(&swept, &Admission::Local),
            RedeemOutcome::NotFound
        ));
        tickets.0.lock().unwrap().sweep(elapsed + EXPIRED_LIFETIME);
        assert!(matches!(
            tickets.redeem(&swept, &phone),
            RedeemOutcome::NotFound
        ));
    }

    #[test]
    fn protocol_p1_expiry_history_is_bounded() {
        let tickets = Tickets::default();
        let elapsed = SystemTime::now() - Duration::from_secs(1);
        let expire = || {
            let ticket = tickets.issue_until(Admission::Local, terminal(), elapsed);
            assert!(matches!(
                tickets.redeem(&ticket, &Admission::Local),
                RedeemOutcome::Expired
            ));
            ticket
        };
        let first = expire();
        for _ in 0..MAX_EXPIRED - 1 {
            expire();
        }
        let newest = expire();
        assert!(matches!(
            tickets.redeem(&first, &Admission::Local),
            RedeemOutcome::NotFound
        ));
        assert!(matches!(
            tickets.redeem(&newest, &Admission::Local),
            RedeemOutcome::Expired
        ));
    }

    #[tokio::test]
    async fn abandoned_download_releases_capacity_without_another_request() {
        let tickets = std::sync::Arc::new(Tickets::default());
        let (outbox, _queue) = super::super::outbox::Outbox::new();
        let ticket = tickets.issue(
            Admission::Local,
            Purpose::Download {
                message: "held".into(),
                reservation: outbox.reserve().unwrap(),
            },
        );
        assert!(outbox.retained() > 0);
        tickets
            .0
            .lock()
            .unwrap()
            .active
            .get_mut(&ticket)
            .unwrap()
            .expires = SystemTime::now();
        let expire = tickets.clone();
        let task = tokio::spawn(async move { expire.expiring().await });
        tokio::time::timeout(Duration::from_secs(3), async {
            while outbox.retained() != 0 {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap();
        task.abort();
        assert!(outbox.reserve().is_some());
    }
}
