//! Ephemeral Chat state on the Machine that owns a Session.
use std::collections::HashMap;
use std::sync::{Mutex, MutexGuard};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use loopflow_execution::engine::{Error, ErrorCode};
use loopflow_model::contract::{
    ContinuitySeat, DraftText, SessionContinuity, SessionDraft, SessionDraftClaim,
    SessionReadingHandoff, TranscriptItemKey, UnixMillis,
};
use loopflow_model::durable::MachineId;
use loopflow_model::id::LfSessionId;
use loopflow_storage::StoreError;
use tokio::sync::watch;
use uuid::Uuid;

use super::service::{lock, unavailable};

const MAX_DRAFT_BYTES: usize = 64 * 1024;
const MAX_SESSIONS: usize = 1024;
const IDLE_TTL: Duration = Duration::from_secs(24 * 60 * 60);

#[derive(Debug, Default)]
pub(crate) struct SessionContinuityStore {
    entries: Mutex<HashMap<LfSessionId, Entry>>,
}

/// The locked entries and the Machine that recorded the Session.
type Verified<'a> = (
    MutexGuard<'a, HashMap<LfSessionId, Entry>>,
    Option<MachineId>,
);

#[derive(Debug)]
struct Entry {
    text: DraftText,
    state: watch::Sender<SessionContinuity>,
    updated: SystemTime,
}

impl Entry {
    fn new(session: LfSessionId, machine: Option<MachineId>, now: SystemTime) -> Self {
        Self {
            text: DraftText(String::new()),
            state: watch::Sender::new(empty(session, machine)),
            updated: now,
        }
    }

    fn is_empty(&self) -> bool {
        let state = self.state.borrow();
        state.draft.is_none() && state.handoff.is_none() && state.claimed_draft_revision.is_none()
    }

    fn replace_draft(
        &mut self,
        seat: &ContinuitySeat,
        id: Option<String>,
        text: DraftText,
        now: SystemTime,
    ) -> Result<Option<SessionDraft>, Error> {
        if self
            .state
            .borrow()
            .draft
            .as_ref()
            .is_some_and(|draft| draft.holder.id != seat.id)
        {
            return Err(Error::new(
                ErrorCode::Conflict,
                "Another seat holds the draft",
            ));
        }
        self.text = text;
        Ok(id.map(|id| SessionDraft {
            id,
            holder: seat.clone(),
            char_count: self.text.0.chars().count() as u32,
            updated_at: unix_millis(now),
            revision: Uuid::new_v4().to_string(),
        }))
    }

    fn publish(&mut self, now: SystemTime, update: impl FnOnce(&mut SessionContinuity)) {
        self.updated = now;
        self.state.send_modify(update);
    }
}

impl SessionContinuityStore {
    pub(crate) fn read(&self, session: &LfSessionId) -> Result<SessionContinuity, Error> {
        let (entries, machine) = self.verified(session)?;
        Ok(entries.get(session).map_or_else(
            || empty(session.clone(), machine),
            |entry| entry.state.borrow().clone(),
        ))
    }

    pub(super) fn subscribe(
        &self,
        session: LfSessionId,
    ) -> Result<watch::Receiver<SessionContinuity>, Error> {
        let (mut entries, machine) = self.verified(&session)?;
        if let Some(entry) = entries.get(&session) {
            return Ok(entry.state.subscribe());
        }
        let now = SystemTime::now();
        prune(&mut entries, now);
        let entry = Entry::new(session.clone(), machine, now);
        let receiver = entry.state.subscribe();
        admit(&mut entries, session, entry)?;
        Ok(receiver)
    }

    pub(super) fn set(
        &self,
        session: LfSessionId,
        seat: ContinuitySeat,
        draft_id: Option<String>,
        text: DraftText,
    ) -> Result<SessionContinuity, Error> {
        validate_seat(&seat)?;
        validate_draft(draft_id.as_deref(), Some(&text))?;
        self.update(session, |entry, now| {
            let draft = entry.replace_draft(&seat, draft_id, text, now)?;
            entry.publish(now, |state| state.draft = draft);
            Ok(entry.state.borrow().clone())
        })
    }

    pub(super) fn clear_sent_draft(&self, session: &LfSessionId, key: &str) {
        let mut entries = lock(&self.entries);
        let Some(entry) = entries.get_mut(session) else {
            return;
        };
        if entry
            .state
            .borrow()
            .draft
            .as_ref()
            .is_some_and(|draft| draft.id == key)
        {
            entry.text.0 = String::new();
            entry.publish(SystemTime::now(), |state| state.draft = None);
            if entry.is_empty() && entry.state.receiver_count() == 0 {
                entries.remove(session);
            }
        }
    }

    pub(super) fn claim(
        &self,
        session: LfSessionId,
        seat: ContinuitySeat,
    ) -> Result<SessionDraftClaim, Error> {
        validate_seat(&seat)?;
        self.update(session, |entry, now| {
            let mut draft = entry.state.borrow().draft.clone().ok_or_else(|| {
                Error::new(ErrorCode::NotFound, "This Session has no draft to claim")
            })?;
            if draft.holder.id != seat.id {
                draft.holder = seat;
                draft.updated_at = unix_millis(now);
                let claimed_revision =
                    std::mem::replace(&mut draft.revision, Uuid::new_v4().to_string());
                entry.publish(now, |state| {
                    state.draft = Some(draft);
                    state.claimed_draft_revision = Some(claimed_revision);
                });
            }
            Ok(SessionDraftClaim {
                text: entry.text.clone(),
                continuity: entry.state.borrow().clone(),
            })
        })
    }

    pub(super) fn handoff(
        &self,
        session: LfSessionId,
        seat: ContinuitySeat,
        last_read_key: TranscriptItemKey,
        draft_id: Option<String>,
        draft: Option<DraftText>,
        expected_draft_revision: Option<&str>,
    ) -> Result<SessionContinuity, Error> {
        validate_seat(&seat)?;
        validate_draft(draft_id.as_deref(), draft.as_ref())?;
        if last_read_key.source_gen.len() > 512 || last_read_key.record_locator.len() > 512 {
            return Err(invalid(
                "Transcript item key fields may hold up to 512 bytes",
            ));
        }
        self.update(session, |entry, now| {
            if draft.is_some() || expected_draft_revision.is_some() {
                let state = entry.state.borrow();
                if state.draft.as_ref().map(|draft| draft.revision.as_str())
                    != expected_draft_revision
                {
                    return Err(Error::new(ErrorCode::Conflict, "Draft revision changed"));
                }
            }
            let metadata = draft
                .map(|text| entry.replace_draft(&seat, draft_id, text, now))
                .transpose()?;
            entry.publish(now, |state| {
                if let Some(metadata) = metadata {
                    state.draft = metadata;
                }
                state.handoff = Some(SessionReadingHandoff {
                    from: seat,
                    last_read_key,
                    handed_off_at: unix_millis(now),
                });
            });
            Ok(entry.state.borrow().clone())
        })
    }

    fn update<T>(
        &self,
        session: LfSessionId,
        update: impl FnOnce(&mut Entry, SystemTime) -> Result<T, Error>,
    ) -> Result<T, Error> {
        let (mut entries, machine) = self.verified(&session)?;
        let now = SystemTime::now();
        prune(&mut entries, now);
        if let Some(entry) = entries.get_mut(&session) {
            let result = update(entry, now);
            if entry.is_empty() && entry.state.receiver_count() == 0 {
                entries.remove(&session);
            }
            return result;
        }
        let mut entry = Entry::new(session.clone(), machine, now);
        let result = update(&mut entry, now)?;
        if !entry.is_empty() {
            admit(&mut entries, session, entry)?;
        }
        Ok(result)
    }

    // No disk work under the continuity lock, and no repeat registry reads for
    // tracked Sessions. An untouched Session's read doesn't allocate a slot.
    fn verified(&self, session: &LfSessionId) -> Result<Verified<'_>, Error> {
        let entries = lock(&self.entries);
        if let Some(entry) = entries.get(session) {
            let machine = entry.state.borrow().machine_id.clone();
            return Ok((entries, machine));
        }
        drop(entries);
        if let Some(store) =
            loopflow_execution::store::read_existing_registry().map_err(unavailable)?
        {
            if store
                .sqlite
                .session(session.as_str())
                .map_err(unavailable)?
                .is_some()
            {
                let machine = match store.sqlite.saved_local_machine() {
                    Ok(machine) => Some(machine.id),
                    Err(
                        StoreError::NotFound
                        | StoreError::Sqlite(rusqlite::Error::QueryReturnedNoRows),
                    ) => None,
                    Err(error) => return Err(unavailable(error)),
                };
                return Ok((lock(&self.entries), machine));
            }
        }
        Err(Error::new(
            ErrorCode::NotFound,
            "No record of this Session on this Machine",
        ))
    }
}

fn empty(session_id: LfSessionId, machine_id: Option<MachineId>) -> SessionContinuity {
    SessionContinuity {
        session_id,
        machine_id,
        draft: None,
        handoff: None,
        claimed_draft_revision: None,
    }
}

fn prune(entries: &mut HashMap<LfSessionId, Entry>, now: SystemTime) {
    entries.retain(|_, entry| {
        let expired = now
            .duration_since(entry.updated)
            .is_ok_and(|age| age >= IDLE_TTL);
        if entry.state.receiver_count() == 0 {
            return !expired && !entry.is_empty();
        }
        if expired && !entry.is_empty() {
            entry.text.0 = String::new();
            entry.publish(now, |state| {
                state.draft = None;
                state.handoff = None;
                state.claimed_draft_revision = None;
            });
        }
        true
    });
}

// Check before locking entries. A concurrent admission can still race this
// notice, but the receipt is enforced again at steer admission.
fn validate_draft(id: Option<&str>, text: Option<&DraftText>) -> Result<(), Error> {
    let bytes = text.map_or(0, |text| text.0.len());
    if bytes > MAX_DRAFT_BYTES {
        return Err(invalid("Draft exceeds 64 KiB"));
    }
    let id = match (bytes, id) {
        (0, None) => return Ok(()),
        (0, Some(_)) => {
            return Err(invalid(
                "An empty or omitted draft requires a null draft_id",
            ))
        }
        (_, Some(id)) if (1..=128).contains(&id.len()) => id,
        _ => return Err(invalid("Draft ID must contain 1–128 bytes")),
    };
    let store = loopflow_execution::store::read_existing_registry()
        .map_err(unavailable)?
        .ok_or_else(|| {
            Error::new(
                ErrorCode::NotFound,
                "No record of this Session on this Machine",
            )
        })?;
    if store.sqlite.is_steer_admitted(id).map_err(unavailable)? {
        return Err(
            Error::new(ErrorCode::Conflict, "This draft was already sent.")
                .with(serde_json::json!({"reason": "draft_sent"})),
        );
    }
    Ok(())
}

fn admit(
    entries: &mut HashMap<LfSessionId, Entry>,
    session: LfSessionId,
    entry: Entry,
) -> Result<(), Error> {
    if entries.len() == MAX_SESSIONS {
        let oldest = entries
            .iter()
            .filter(|(_, entry)| entry.state.receiver_count() == 0)
            .min_by_key(|(_, entry)| entry.updated)
            .map(|(session, _)| session.clone())
            .ok_or_else(|| Error::new(ErrorCode::Busy, "Session continuity is at capacity"))?;
        entries.remove(&oldest);
    }
    entries.insert(session, entry);
    Ok(())
}

fn unix_millis(now: SystemTime) -> UnixMillis {
    UnixMillis(
        now.duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis() as i64,
    )
}

fn validate_seat(seat: &ContinuitySeat) -> Result<(), Error> {
    if !(1..=128).contains(&seat.id.len()) || !(1..=64).contains(&seat.device.len()) {
        return Err(invalid(
            "Seat ID must contain 1–128 bytes and device must contain 1–64 bytes",
        ));
    }
    Ok(())
}

fn invalid(message: &str) -> Error {
    Error::new(ErrorCode::Invalid, message)
}

#[cfg(test)]
mod tests {
    use super::*;
    use loopflow_execution::journal::TestLedgerGuard;
    use loopflow_execution::store::{default_db_path, opening::open_ephemeral};

    fn registered_session() -> (TestLedgerGuard, LfSessionId) {
        let ledger = TestLedgerGuard::new();
        let session = LfSessionId::from("session_00000000000000000000000000000001");
        open_ephemeral(&default_db_path()).unwrap().test_session(
            session.as_str(),
            &loopflow_storage::session_record::new_artifact_key(),
        );
        (ledger, session)
    }

    #[test]
    fn draft_id_is_present_only_with_text_and_bounded_in_bytes() {
        let (_ledger, _) = registered_session();
        let text = DraftText("private".into());
        let empty = DraftText(String::new());
        for (id, draft) in [
            (None, Some(&text)),
            (Some(""), Some(&text)),
            (Some("draft"), None),
            (Some("draft"), Some(&empty)),
            (Some("é".repeat(65).as_str()), Some(&text)),
        ] {
            assert_eq!(
                validate_draft(id, draft).unwrap_err().code,
                ErrorCode::Invalid
            );
        }
        validate_draft(Some(&"é".repeat(64)), Some(&text)).unwrap();
        validate_draft(None, Some(&empty)).unwrap();
        validate_draft(None, None).unwrap();
    }

    #[test]
    fn claimed_revision_outlasts_the_cleared_draft_until_idle_prune() {
        let store = SessionContinuityStore::default();
        let (_ledger, session) = registered_session();
        let mac = ContinuitySeat {
            id: "mac".into(),
            device: "Mac".into(),
        };
        let phone = ContinuitySeat {
            id: "phone".into(),
            device: "iPhone".into(),
        };
        let saved = store
            .set(
                session.clone(),
                mac,
                Some("draft".into()),
                DraftText("private".into()),
            )
            .unwrap()
            .draft
            .unwrap();
        let claimed = store.claim(session.clone(), phone).unwrap();
        assert_eq!(
            claimed.continuity.claimed_draft_revision.as_ref(),
            Some(&saved.revision)
        );
        let transferred = claimed.continuity.draft.as_ref().unwrap();
        assert_eq!(transferred.id, saved.id);
        assert_ne!(transferred.revision, saved.revision);
        let mut watch = store.subscribe(session.clone()).unwrap();
        store.clear_sent_draft(&session, "different");
        assert!(!watch.has_changed().unwrap());
        store.clear_sent_draft(&session, &saved.id);
        assert!(watch.has_changed().unwrap());
        let cleared = watch.borrow_and_update().clone();
        drop(watch);
        assert!(lock(&store.entries)[&session].text.0.is_empty());
        assert!(cleared.draft.is_none());
        assert_eq!(cleared.claimed_draft_revision, Some(saved.revision));
        assert_eq!(*store.subscribe(session.clone()).unwrap().borrow(), cleared);

        let mut entries = lock(&store.entries);
        let now = entries[&session].updated + IDLE_TTL;
        prune(&mut entries, now);
        assert!(!entries.contains_key(&session));
    }

    #[test]
    fn idle_draft_expires_without_breaking_its_live_watch() {
        let store = SessionContinuityStore::default();
        let (_ledger, session) = registered_session();
        let old = SystemTime::now() - IDLE_TTL;
        let entry = Entry::new(session.clone(), None, old);
        let mut watch = entry.state.subscribe();
        lock(&store.entries).insert(session.clone(), entry);
        let seat = ContinuitySeat {
            id: "mac".into(),
            device: "Mac".into(),
        };
        let text = "private 🦊".to_owned();
        let saved = store
            .set(
                session.clone(),
                seat.clone(),
                Some("draft".into()),
                DraftText(text.clone()),
            )
            .unwrap();
        assert_eq!(saved.draft.as_ref().unwrap().char_count, 9);
        assert_eq!(*watch.borrow_and_update(), saved);
        assert!(!format!("{store:?}").contains(&text));
        lock(&store.entries).get_mut(&session).unwrap().updated = old;
        assert_eq!(
            store.claim(session.clone(), seat.clone()).unwrap_err().code,
            ErrorCode::NotFound
        );
        assert!(watch.has_changed().unwrap());
        assert_eq!(*watch.borrow_and_update(), empty(session.clone(), None));
        assert!(lock(&store.entries)[&session].text.0.is_empty());
        let reopened = store
            .set(session.clone(), seat, Some("draft".into()), DraftText(text))
            .unwrap();
        assert_eq!(*watch.borrow_and_update(), reopened);
    }

    #[test]
    fn capacity_evicts_the_oldest_idle_entry_without_replacing_a_live_watch() {
        let now = SystemTime::now();
        let mut entries = HashMap::new();
        let mut watches = Vec::new();
        for index in 0..MAX_SESSIONS {
            let id = LfSessionId::from(format!("session_{index:032x}"));
            let entry = Entry::new(id.clone(), None, now + Duration::from_secs(index as u64));
            watches.push(entry.state.subscribe());
            admit(&mut entries, id, entry).unwrap();
        }
        let extra = LfSessionId::from(format!("session_{MAX_SESSIONS:032x}"));
        let admit_extra = |entries: &mut HashMap<_, _>| {
            admit(entries, extra.clone(), Entry::new(extra.clone(), None, now))
        };
        assert_eq!(admit_extra(&mut entries).unwrap_err().code, ErrorCode::Busy);
        drop(watches.remove(1));
        drop(watches.remove(1));
        admit_extra(&mut entries).unwrap();
        assert!(!entries.contains_key(&LfSessionId::from(
            "session_00000000000000000000000000000001"
        )));
        assert!(entries.contains_key(&LfSessionId::from(
            "session_00000000000000000000000000000002"
        )));
        assert_eq!(entries.len(), MAX_SESSIONS);
        assert!(watches[0].has_changed().is_ok());
    }
}
