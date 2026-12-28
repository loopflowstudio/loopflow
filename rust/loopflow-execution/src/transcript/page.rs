//! The bounded read composes a provider page with the Session's thread order
//! and recorded turn facts.

mod copied;

use std::hash::{DefaultHasher, Hash, Hasher};

use anyhow::{ensure, Result};
use loopflow_harness::transcript::{
    page::{read_chunk, read_page, CursorExpired, RawTranscriptPage, PAGE_BYTES, PAGE_ITEMS},
    rfc3339, ExpiryPolicy, Source,
};
use loopflow_harness::HarnessKind;
use loopflow_model::contract::{
    HarnessModel, ProviderTimestamp, SessionTranscriptPage, TranscriptContent,
    TranscriptConversation, TranscriptItemChunk, TranscriptItemContent, TranscriptRetention,
    TranscriptRetentionPolicy, TranscriptSession, TranscriptTurn, TranscriptTurnFact,
    TranscriptTurnProvenance, TranscriptTurnState, TranscriptWindow, UnixSeconds,
};
use loopflow_model::id::AgentSessionId;
use loopflow_storage::session::LfSession;
use loopflow_storage::sqlite::{CurrentConversation, SqliteStore};

use super::{gone, locate, Gap, Located, ThreadFacts, TurnFacts};
use crate::engine::{Error, ErrorCode};
use crate::observe::{self, TranscriptProblem};
use crate::ops::session::{
    recorded_end, session_not_found,
    switch::{model_switch_capability, project_pending_agent},
};
use crate::store::session_projection::session_summary;

/// The live preview uses the same bounded provider tail and recorded end as
/// the canonical page. It needs neither older threads nor the encoded page.
pub fn session_running_turn(store: &SqliteStore, id: &str) -> Result<Option<TranscriptTurn>> {
    let session = Session::read(store, id)?.ok_or_else(|| missing(id))?;
    let Some(active) = &session.active else {
        return Ok(None);
    };
    if !session.record.interactive
        || crate::ops::session::ended_at(store, &session.record)?.is_some()
    {
        return Ok(None);
    }
    let conversation = session.conversation(Some(&active.provider), &active.thread)?;
    let Page::Provider { mut page, epoch } = conversation.read(Cursor::Tail)? else {
        return Ok(None);
    };
    let Some(mut turn) = page.turns.pop() else {
        return Ok(None);
    };
    session.apply_recorded_end(&conversation, &mut turn, page.window.trailing_partial)?;
    let generation = conversation.source_gen(&page.window.source_gen, epoch);
    canonicalize_turn(conversation.key, &mut turn, &generation, epoch);
    Ok((turn.state == TranscriptTurnState::Running).then_some(turn))
}

pub fn session_transcript_page(
    store: &SqliteStore,
    id: &str,
    before: Option<&str>,
) -> Result<SessionTranscriptPage> {
    let page = match Session::read(store, id)? {
        Some(session) => local_page(session, before)?,
        None => copied::page(store, id, before)?,
    };
    ensure!(
        serde_json::to_vec(&page)?.len() <= PAGE_BYTES,
        "transcript page exceeds the encoded byte budget"
    );
    Ok(page)
}

fn local_page(session: Session<'_>, before: Option<&str>) -> Result<SessionTranscriptPage> {
    if let Some(before) = before {
        let (key, cursor) = Cursor::parse(before)?;
        let threads = session.threads()?;
        let (thread, earlier) = session.pick(&threads, key)?;
        let reading = session.conversation(thread.harness.as_deref(), &thread.thread)?;
        let page = reading.read(cursor)?;
        session.assemble(&reading, page, Some(thread), earlier)
    } else if let Some(active) = &session.active {
        let reading = session.conversation(Some(&active.provider), &active.thread)?;
        let tail = reading.read(Cursor::Tail)?;
        // A long conversation already has a native before cursor. The hot
        // path does not load the Session's recorded turns to wrap that cursor.
        let threads = match &tail {
            Page::Provider { page, .. } if page.window.older.is_some() => Vec::new(),
            _ => session.threads()?,
        };
        let (thread, earlier) = if threads.is_empty() {
            (None, None)
        } else {
            let (thread, earlier) = session.pick(&threads, reading.key)?;
            (Some(thread), earlier)
        };
        session.assemble(&reading, tail, thread, earlier)
    } else {
        let threads = session.threads()?;
        if let Some((thread, earlier)) = threads.split_last() {
            let reading = session.conversation(thread.harness.as_deref(), &thread.thread)?;
            let tail = reading.read(Cursor::Tail)?;
            let earlier = earlier.last().map(|thread| session.thread_key(thread));
            session.assemble(&reading, tail, Some(thread), earlier)
        } else {
            session.page(None)
        }
    }
}

pub fn session_transcript_chunk(
    store: &SqliteStore,
    id: &str,
    more: &str,
) -> Result<TranscriptItemChunk> {
    let (key, cursor) = Cursor::parse(more)?;
    let Cursor::Provider { epoch, token } = cursor else {
        return Err(CursorExpired.into());
    };
    let Some(session) = Session::read(store, id)? else {
        return copied::chunk(store, id, key, epoch, token);
    };
    let conversation = match &session.active {
        Some(active) if session.key(Some(&active.provider), &active.thread) == key => {
            session.conversation(Some(&active.provider), &active.thread)?
        }
        _ => {
            let threads = session.threads()?;
            let (thread, _) = session.pick(&threads, key)?;
            session.conversation(thread.harness.as_deref(), &thread.thread)?
        }
    };
    let (harness, source) = conversation.cursor_source(epoch)?;
    let mut chunk = read_chunk(harness, &source, token).map_err(|error| {
        if observe::transcript_missing(&error) {
            CursorExpired.into()
        } else {
            error
        }
    })?;
    wrap(conversation.key, &mut chunk.more, epoch);
    Ok(chunk)
}

struct Session<'a> {
    store: &'a SqliteStore,
    record: LfSession,
    active: Option<CurrentConversation>,
}

impl<'a> Session<'a> {
    fn read(store: &'a SqliteStore, id: &str) -> Result<Option<Self>> {
        let Some(session) = store.session(id)? else {
            return Ok(None);
        };
        let active = store.current_conversation(session.id.as_str())?;
        Ok(Some(Self {
            store,
            record: session,
            active,
        }))
    }

    fn page(&self, conversation: Option<TranscriptConversation>) -> Result<SessionTranscriptPage> {
        let mut summary = session_summary(
            self.store,
            &self.record.id,
            loopflow_storage::rows::now_unix(),
        )?
        .ok_or_else(|| session_not_found(&self.record.id))?;
        let model_switch = model_switch_capability(self.store, &summary, self.active.is_some());
        project_pending_agent(self.store, &mut summary)?;
        Ok(SessionTranscriptPage {
            session_id: self.record.id.clone(),
            session: TranscriptSession {
                interactive: self.record.interactive,
                title: label(&self.record.title),
                skill: self.record.skill.as_deref().map(label),
                ended_at: recorded_end(&summary).map(UnixSeconds),
                agent: session_agent(summary.provider.as_deref(), summary.model.as_deref()),
                model_switch,
            },
            conversation,
        })
    }

    fn key(&self, harness: Option<&str>, thread: &AgentSessionId) -> u64 {
        digest((&self.record.id, harness, thread))
    }

    fn thread_key(&self, thread: &ThreadFacts) -> u64 {
        self.key(thread.harness.as_deref(), &thread.thread)
    }

    fn threads(&self) -> Result<Vec<ThreadFacts>> {
        let mut threads = self.store.session_turn_facts(self.record.id.as_str())?;
        if let Some(active) = &self.active {
            if let Some(index) = threads
                .iter()
                .position(|thread| thread.thread == active.thread)
            {
                let mut thread = threads.remove(index);
                thread.harness = Some(active.provider.clone());
                // A Session may return to an earlier thread. Keep every other
                // conversation reachable from its now-active tail.
                threads.push(thread);
            }
        }
        Ok(threads)
    }

    fn pick<'t>(
        &self,
        threads: &'t [ThreadFacts],
        key: u64,
    ) -> Result<(&'t ThreadFacts, Option<u64>)> {
        let index = threads
            .iter()
            .position(|thread| self.thread_key(thread) == key)
            .ok_or(CursorExpired)?;
        let earlier = index.checked_sub(1).map(|i| self.thread_key(&threads[i]));
        Ok((&threads[index], earlier))
    }

    fn conversation(&self, name: Option<&str>, thread: &AgentSessionId) -> Result<Conversation> {
        let name = name.filter(|name| !name.is_empty());
        let harness = name.and_then(HarnessKind::parse);
        let located = match harness {
            Some(harness) => match locate(self.store, harness, thread, &self.record.cwd) {
                Ok(located) => Ok(located),
                Err(error) if error.is::<loopflow_storage::StoreError>() => return Err(error),
                Err(error) => Err(format!("{error:#}")),
            },
            None => Err(match name {
                Some(name) => format!("no transcript reader for {name:?}"),
                None => "provider not recorded".into(),
            }),
        };
        Ok(Conversation {
            key: self.key(name, thread),
            harness,
            name: name.map(str::to_owned),
            thread: thread.clone(),
            located,
        })
    }

    fn assemble(
        &self,
        conversation: &Conversation,
        inner: Page,
        facts: Option<&ThreadFacts>,
        earlier: Option<u64>,
    ) -> Result<SessionTranscriptPage> {
        let assemble = |retention, window, content| {
            self.page(Some(TranscriptConversation {
                harness: conversation.name.clone(),
                agent_session_id: conversation.thread.clone(),
                retention,
                window,
                content,
            }))
        };
        let previous = earlier.map(|key| Cursor::Tail.token(key));
        Ok(match inner {
            Page::Provider { page, epoch } => {
                let RawTranscriptPage {
                    mut window,
                    mut turns,
                } = page;
                if !self.record.interactive && window.older.is_none() && previous.is_none() {
                    if let Some(turn) = turns.first_mut().filter(|turn| turn.key.is_some()) {
                        match self.retry_provenance() {
                            Ok(Some(provenance)) => turn.provenance = Some(provenance),
                            Ok(None) => {}
                            Err(error) => {
                                tracing::warn!(%error, session=%self.record.id, "could not read turn retry provenance")
                            }
                        }
                    }
                }
                let retention = conversation.retention(window.last_written_at.map(|at| at.0));
                window.source_gen = conversation.source_gen(&window.source_gen, epoch);
                canonicalize_page(conversation.key, epoch, previous, &mut window, &mut turns);
                if let Some(turn) = turns.last_mut() {
                    self.apply_recorded_end(conversation, turn, window.trailing_partial)?;
                }
                assemble(retention, window, TranscriptContent::Read { turns })?
            }
            Page::Facts { unreadable, before } => {
                let turns = facts.map_or(&[][..], |facts| facts.turns.as_slice());
                let written = facts.and_then(ThreadFacts::last_at);
                let retention = conversation.retention(written);
                let window = TranscriptWindow {
                    source_gen: format!("facts_{:016x}", conversation.key),
                    older: previous,
                    trailing_partial: false,
                    source_bytes: None,
                    last_written_at: None,
                };
                let content = if let Some(reason) = unreadable {
                    TranscriptContent::Unreadable {
                        reason: label(&reason),
                        facts: Vec::new(),
                    }
                } else {
                    let reason = match (&conversation.located, conversation.harness) {
                        (Ok(Located::Gone(gap)), Some(harness)) => {
                            let expired_at = retention
                                .expires_after
                                .map(|at| at.0)
                                .filter(|at| at.checked_add(1).is_some_and(observe::deadline));
                            gone(harness, gap, expired_at)
                        }
                        _ => {
                            let name = conversation
                                .name
                                .as_deref()
                                .expect("missing source has a known provider");
                            format!("missing at {name}")
                        }
                    };
                    TranscriptContent::FactsOnly {
                        reason,
                        facts: Vec::new(),
                    }
                };
                let mut page = assemble(retention, window, content)?;
                page_facts(conversation.key, &mut page, turns, before)?;
                page
            }
        })
    }

    fn apply_recorded_end(
        &self,
        conversation: &Conversation,
        turn: &mut TranscriptTurn,
        trailing_partial: bool,
    ) -> Result<()> {
        // A recorded end can beat the provider's last JSONL write.
        if let (false, TranscriptTurnState::Running, Some(id)) =
            (trailing_partial, turn.state, &turn.id)
        {
            if let Some((at, status)) =
                self.store
                    .recorded_turn_end(self.record.id.as_str(), &conversation.thread, id)?
            {
                turn.state = if status.is_some_and(|status| status.contains("interrupt")) {
                    TranscriptTurnState::Interrupted
                } else {
                    TranscriptTurnState::Ended
                };
                turn.ended_at = rfc3339(at).map(ProviderTimestamp);
            }
        }
        Ok(())
    }

    fn retry_provenance(&self) -> Result<Option<TranscriptTurnProvenance>> {
        let Some((run_id, step_id)) = self.store.session_run_step(&self.record.id)? else {
            return Ok(None);
        };
        let Some(run) = self.store.run(&run_id)? else {
            return Ok(None);
        };
        Ok(run.steps.windows(2).find_map(|pair| {
            let [previous, current] = pair else {
                return None;
            };
            if current.id != step_id
                || current.node.is_none()
                || current.node != previous.node
                || previous.stop.is_some()
                || previous.ended_at.is_none()
            {
                return None;
            }
            let reason = match previous.exit_code {
                Some(0) => return None,
                Some(code) => previous
                    .error
                    .clone()
                    .unwrap_or_else(|| format!("Process exited with status {code}")),
                None => previous.error.clone()?,
            };
            Some(TranscriptTurnProvenance::Retried {
                step: label(self.record.skill.as_deref().unwrap_or("Step")),
                reason: label(&reason),
            })
        }))
    }
}

struct Conversation {
    key: u64,
    harness: Option<HarnessKind>,
    name: Option<String>,
    thread: AgentSessionId,
    located: Result<Located, String>,
}

impl Conversation {
    fn source_gen(&self, generation: &str, epoch: u64) -> String {
        format!("gen_{:016x}", digest((self.key, generation, epoch)))
    }

    fn read(&self, cursor: Cursor<'_>) -> Result<Page> {
        if let Cursor::Provider { epoch, token } = cursor {
            let (harness, source) = self.cursor_source(epoch)?;
            return match read_page(harness, &source, &observe::transcript_request(Some(token))) {
                Ok(page) => Ok(Page::Provider { page, epoch }),
                Err(error) if error.is::<CursorExpired>() => Err(error),
                Err(error) => match TranscriptProblem::from(error) {
                    TranscriptProblem::Missing => Err(CursorExpired.into()),
                    TranscriptProblem::Unreadable(reason) => Ok(Page::Facts {
                        unreadable: Some(reason),
                        before: None,
                    }),
                },
            };
        }
        let unreadable = match &self.located {
            Ok(Located::Found { source, .. }) => {
                let harness = self.harness.expect("located a supported provider");
                let tail = observe::transcript_tail(harness, source);
                match &tail.page {
                    Ok(page) if matches!(cursor, Cursor::Tail) => {
                        return Ok(Page::Provider {
                            page: page.clone(),
                            epoch: tail.file_epoch,
                        });
                    }
                    Ok(_) => return Err(CursorExpired.into()),
                    Err(TranscriptProblem::Missing) => None,
                    Err(TranscriptProblem::Unreadable(reason)) => Some(reason.clone()),
                }
            }
            Ok(Located::Gone(_)) => None,
            Err(reason) => Some(reason.clone()),
        };
        let before = match cursor {
            Cursor::Facts { index, stamp } => Some((index, stamp)),
            _ => None,
        };
        Ok(Page::Facts { unreadable, before })
    }

    fn cursor_source(&self, epoch: u64) -> Result<(HarnessKind, Source)> {
        let (Ok(Located::Found { source, .. }), Some(harness)) = (&self.located, self.harness)
        else {
            return Err(CursorExpired.into());
        };
        if observe::transcript_file_epoch(harness, source).is_some_and(|current| current != epoch) {
            return Err(CursorExpired.into());
        }
        Ok((harness, observe::transcript_source(source)))
    }

    fn retention(&self, at: Option<i64>) -> TranscriptRetention {
        let (path, home) = match &self.located {
            Ok(Located::Found { source, home }) => (Some(source.path()), home.as_deref()),
            Ok(Located::Gone(Gap::FileMissing { home })) => (None, Some(home.as_path())),
            _ => (None, None),
        };
        let policy = self.harness.map_or(ExpiryPolicy::Kept, |harness| {
            observe::transcript_policy(harness, home)
        });
        let expires_after = at.and_then(|at| policy.after(at));
        TranscriptRetention {
            path: path.map(|path| label(&path.to_string_lossy())),
            policy: match policy {
                ExpiryPolicy::Kept => TranscriptRetentionPolicy::Kept {},
                ExpiryPolicy::ClaudeCleanup { days, settings } => {
                    TranscriptRetentionPolicy::ClaudeCleanup {
                        days,
                        settings: settings.as_deref().map(label),
                    }
                }
            },
            expires_after: expires_after.map(UnixSeconds),
        }
    }
}

fn missing(id: &str) -> Error {
    Error::new(ErrorCode::NotFound, format!("Session {id} was not found"))
        .with(serde_json::json!({ "id": id }))
}

fn canonicalize_page(
    key: u64,
    epoch: u64,
    previous: Option<String>,
    window: &mut TranscriptWindow,
    turns: &mut [TranscriptTurn],
) {
    wrap(key, &mut window.older, epoch);
    window.older = window.older.take().or(previous);
    for turn in turns {
        canonicalize_turn(key, turn, &window.source_gen, epoch);
    }
}

fn canonicalize_turn(thread_key: u64, turn: &mut TranscriptTurn, generation: &str, epoch: u64) {
    if let Some(key) = &mut turn.key {
        generation.clone_into(&mut key.source_gen);
    }
    for item in &mut turn.items {
        generation.clone_into(&mut item.key.source_gen);
        match &mut item.content {
            TranscriptItemContent::Request { body, .. }
            | TranscriptItemContent::Message { body, .. }
            | TranscriptItemContent::Thought { body } => wrap(thread_key, &mut body.more, epoch),
            TranscriptItemContent::Tool { input, output, .. } => {
                for body in input.iter_mut().chain(output.iter_mut()) {
                    wrap(thread_key, &mut body.more, epoch);
                }
            }
            _ => {}
        }
    }
}

fn wrap(thread_key: u64, more: &mut Option<String>, epoch: u64) {
    if let Some(raw) = more {
        *raw = Cursor::Provider { epoch, token: raw }.token(thread_key);
    }
}

enum Page {
    Provider {
        page: RawTranscriptPage,
        epoch: u64,
    },
    Facts {
        unreadable: Option<String>,
        before: Option<(usize, u64)>,
    },
}

fn page_facts(
    key: u64,
    page: &mut SessionTranscriptPage,
    turns: &[TurnFacts],
    before: Option<(usize, u64)>,
) -> Result<()> {
    let end = match before {
        None => turns.len(),
        Some((index, stamp))
            if turns
                .get(index)
                .is_some_and(|turn| digest(&turn.turn) == stamp) =>
        {
            index
        }
        Some(_) => return Err(CursorExpired.into()),
    };
    // Allow for the longest facts cursor replacing the cross-thread token.
    let mut remaining = PAGE_BYTES.saturating_sub(serde_json::to_vec(page)?.len() + 96);
    let Some(TranscriptConversation {
        window,
        content:
            TranscriptContent::FactsOnly { facts, .. } | TranscriptContent::Unreadable { facts, .. },
        ..
    }) = &mut page.conversation
    else {
        unreachable!("turn facts are only used when provider text is unavailable");
    };
    let mut start = end;
    for turn in turns[..end].iter().rev().take(PAGE_ITEMS) {
        let fact = TranscriptTurnFact {
            turn: label(&turn.turn),
            started_at: turn.started_at.map(UnixSeconds),
            settled_at: turn.settled_at.map(UnixSeconds),
            status: turn.status.as_deref().map(label),
        };
        let bytes = serde_json::to_vec(&fact)?.len() + 1;
        let Some(left) = remaining.checked_sub(bytes) else {
            break;
        };
        remaining = left;
        facts.push(fact);
        start -= 1;
    }
    ensure!(
        end == 0 || start < end,
        "transcript fact cannot fit the byte budget"
    );
    facts.reverse();
    if start > 0 {
        window.older = Some(
            Cursor::Facts {
                index: start,
                stamp: digest(&turns[start].turn),
            }
            .token(key),
        );
    }
    Ok(())
}

fn session_agent(provider: Option<&str>, model: Option<&str>) -> Option<HarnessModel> {
    loopflow_harness::named_model(provider.map(bounded_label), model.map(bounded_label))
}

fn label(s: &str) -> String {
    bounded_label(s).to_owned()
}

fn bounded_label(s: &str) -> &str {
    &s[..s.floor_char_boundary(s.len().min(1024))]
}

enum Cursor<'a> {
    Tail,
    Provider { epoch: u64, token: &'a str },
    Facts { index: usize, stamp: u64 },
}

impl<'a> Cursor<'a> {
    fn parse(token: &'a str) -> Result<(u64, Self), CursorExpired> {
        if token.len() > 640 {
            return Err(CursorExpired);
        }
        let (key, rest) = token
            .strip_prefix("s1:")
            .and_then(|token| token.split_once(':'))
            .ok_or(CursorExpired)?;
        let key = u64::from_str_radix(key, 16).map_err(|_| CursorExpired)?;
        let cursor = if rest == "tail" {
            Self::Tail
        } else if let Some(facts) = rest.strip_prefix("facts:") {
            let (index, stamp) = facts.split_once(':').ok_or(CursorExpired)?;
            Self::Facts {
                index: index.parse().map_err(|_| CursorExpired)?,
                stamp: u64::from_str_radix(stamp, 16).map_err(|_| CursorExpired)?,
            }
        } else {
            let (epoch, token) = rest.split_once(':').ok_or(CursorExpired)?;
            Self::Provider {
                epoch: u64::from_str_radix(epoch, 16).map_err(|_| CursorExpired)?,
                token,
            }
        };
        Ok((key, cursor))
    }

    fn token(&self, key: u64) -> String {
        match self {
            Self::Tail => format!("s1:{key:016x}:tail"),
            Self::Provider { epoch, token } => format!("s1:{key:016x}:{epoch:x}:{token}"),
            Self::Facts { index, stamp } => format!("s1:{key:016x}:facts:{index}:{stamp:016x}"),
        }
    }
}

fn digest(value: impl Hash) -> u64 {
    let mut hash = DefaultHasher::new();
    value.hash(&mut hash);
    hash.finish()
}

#[cfg(test)]
mod tests;
