//! The bounded read composes a provider page with the Session's thread order
//! and recorded turn facts. The legacy transcript export keeps its own shape.

use std::hash::{DefaultHasher, Hash, Hasher};

use anyhow::{ensure, Result};
use loopflow_harness::transcript::{
    page::{read_chunk, read_page, CursorExpired, RawTranscriptPage, PAGE_BYTES, PAGE_ITEMS},
    rfc3339, ExpiryPolicy, Source,
};
use loopflow_harness::HarnessKind;
use loopflow_model::contract::{
    SessionTranscriptPage, TranscriptItemChunk, TranscriptItemContent, TranscriptRetention,
    TranscriptRetentionPolicy, TranscriptSourceState, TranscriptTurnFact, TranscriptTurnState,
    TranscriptWindow,
};
use loopflow_model::id::{AgentSessionId, LfSessionId};
use loopflow_storage::sqlite::{CurrentConversation, SqliteStore};

use super::{locate, session::gone, Gap, Located, ThreadFacts, TurnFacts};
use crate::engine::{Error, ErrorCode};
use crate::observe::{self, TranscriptProblem};

pub fn session_transcript_page(
    store: &SqliteStore,
    id: &str,
    before: Option<&str>,
) -> Result<SessionTranscriptPage> {
    let session = Session::read(store, id)?;
    let page = if let Some(before) = before {
        let (key, cursor) = Cursor::parse(before)?;
        let threads = session.threads()?;
        let (thread, earlier) = session.pick(&threads, key)?;
        let reading = session.conversation(thread.harness.as_deref(), &thread.thread)?;
        let page = reading.read(cursor)?;
        session.assemble(&reading, page, Some(thread), earlier)?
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
        session.assemble(&reading, tail, thread, earlier)?
    } else {
        let threads = session.threads()?;
        if let Some((thread, earlier)) = threads.split_last() {
            let reading = session.conversation(thread.harness.as_deref(), &thread.thread)?;
            let tail = reading.read(Cursor::Tail)?;
            let earlier = earlier.last().map(|thread| session.thread_key(thread));
            session.assemble(&reading, tail, Some(thread), earlier)?
        } else {
            session.empty()
        }
    };
    ensure!(
        serde_json::to_vec(&page)?.len() <= PAGE_BYTES,
        "transcript page exceeds the encoded byte budget"
    );
    Ok(page)
}

pub fn session_transcript_chunk(
    store: &SqliteStore,
    id: &str,
    more: &str,
) -> Result<TranscriptItemChunk> {
    let session = Session::read(store, id)?;
    let (key, cursor) = Cursor::parse(more)?;
    let Cursor::Provider { epoch, token } = cursor else {
        return Err(CursorExpired.into());
    };
    let Some(reading) = session
        .active
        .as_ref()
        .filter(|active| session.key(Some(&active.provider), &active.thread) == key)
        .map(|active| session.conversation(Some(&active.provider), &active.thread))
        .transpose()?
    else {
        let threads = session.threads()?;
        let (thread, _) = session.pick(&threads, key)?;
        let reading = session.conversation(thread.harness.as_deref(), &thread.thread)?;
        return chunk(&reading, epoch, token);
    };
    chunk(&reading, epoch, token)
}

fn chunk(conversation: &Conversation, epoch: u64, token: &str) -> Result<TranscriptItemChunk> {
    let (harness, source) = conversation.source()?;
    check_epoch(harness, source, epoch)?;
    let mut chunk =
        read_chunk(harness, &observe::transcript_source(source), token).map_err(cursor_error)?;
    conversation.wrap(&mut chunk.more, epoch);
    Ok(chunk)
}

struct Session<'a> {
    store: &'a SqliteStore,
    id: LfSessionId,
    cwd: std::path::PathBuf,
    active: Option<CurrentConversation>,
}

impl<'a> Session<'a> {
    fn read(store: &'a SqliteStore, id: &str) -> Result<Self> {
        let session = store.session(id)?.ok_or_else(|| {
            Error::new(ErrorCode::NotFound, format!("Session {id} was not found"))
                .with(serde_json::json!({ "id": id }))
        })?;
        let active = store.current_conversation(session.id.as_str())?;
        Ok(Self {
            store,
            id: session.id,
            cwd: session.cwd,
            active,
        })
    }

    fn empty(&self) -> SessionTranscriptPage {
        SessionTranscriptPage {
            session_id: self.id.clone(),
            harness: None,
            agent_session_id: None,
            source_state: TranscriptSourceState::NoConversation {},
            retention: TranscriptRetention {
                path: None,
                policy: TranscriptRetentionPolicy::Kept {},
                expires_after: None,
            },
            window: TranscriptWindow {
                source_gen: String::new(),
                older: None,
                trailing_partial: false,
                source_bytes: None,
                last_written_at: None,
            },
            turns: Vec::new(),
        }
    }

    fn key(&self, harness: Option<&str>, thread: &AgentSessionId) -> u64 {
        digest((&self.id, harness, thread))
    }

    fn thread_key(&self, thread: &ThreadFacts) -> u64 {
        self.key(thread.harness.as_deref(), &thread.thread)
    }

    fn threads(&self) -> Result<Vec<ThreadFacts>> {
        let mut threads = self.store.session_turn_facts(self.id.as_str())?;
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
        let name = name.unwrap_or_default();
        let harness = HarnessKind::parse(name);
        let located = match harness {
            Some(harness) => match locate(self.store, harness, thread, &self.cwd) {
                Ok(located) => Ok(located),
                Err(error) if error.is::<loopflow_storage::StoreError>() => return Err(error),
                Err(error) => Err(format!("{error:#}")),
            },
            None => Err(format!("no transcript reader for {name:?}")),
        };
        Ok(Conversation {
            key: self.key(Some(name).filter(|_| !name.is_empty()), thread),
            harness,
            name: name.to_owned(),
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
        let mut page = self.empty();
        page.harness = Some(conversation.name.clone());
        page.agent_session_id = Some(conversation.thread.clone());
        let previous = earlier.map(|key| Cursor::Tail.token(key));
        match inner {
            Page::Provider { page: raw, epoch } => {
                page.source_state = TranscriptSourceState::Read {};
                page.retention = conversation.retention(raw.window.last_written_at);
                page.window = raw.window;
                page.turns = raw.turns;
                let generation = format!(
                    "gen_{:016x}",
                    digest((conversation.key, &page.window.source_gen, epoch))
                );
                page.window.source_gen.clone_from(&generation);
                conversation.wrap(&mut page.window.older, epoch);
                page.window.older = page.window.older.or(previous);
                for turn in &mut page.turns {
                    if let Some(key) = &mut turn.key {
                        key.source_gen.clone_from(&generation);
                    }
                    for item in &mut turn.items {
                        item.key.source_gen.clone_from(&generation);
                        match &mut item.content {
                            TranscriptItemContent::Request { body, .. }
                            | TranscriptItemContent::Message { body, .. }
                            | TranscriptItemContent::Thought { body } => {
                                conversation.wrap(&mut body.more, epoch);
                            }
                            TranscriptItemContent::Tool { input, output, .. } => {
                                for body in input.iter_mut().chain(output.iter_mut()) {
                                    conversation.wrap(&mut body.more, epoch);
                                }
                            }
                            _ => {}
                        }
                    }
                }
                if let Some(turn) = page.turns.last_mut() {
                    if let (TranscriptTurnState::Running, Some(id)) = (turn.state, &turn.id) {
                        if let Some((at, status)) = self.store.recorded_turn_end(
                            self.id.as_str(),
                            &conversation.thread,
                            id,
                        )? {
                            turn.state =
                                if status.is_some_and(|status| status.contains("interrupt")) {
                                    TranscriptTurnState::Interrupted
                                } else {
                                    TranscriptTurnState::Ended
                                };
                            turn.ended_at = rfc3339(at);
                        }
                    }
                }
            }
            Page::Facts { unreadable, before } => {
                let turns = facts.map_or(&[][..], |facts| facts.turns.as_slice());
                let written = facts.and_then(ThreadFacts::last_at);
                page.retention = conversation.retention(written);
                page.window.source_gen = format!("facts_{:016x}", conversation.key);
                page.window.older = previous;
                page.source_state = if let Some(reason) = unreadable {
                    TranscriptSourceState::Unreadable {
                        reason: label(&reason),
                        facts: Vec::new(),
                    }
                } else {
                    let reason = match (&conversation.located, conversation.harness) {
                        (Ok(Located::Gone(gap)), Some(harness)) => {
                            let after = page.retention.expires_after;
                            let now = after
                                .filter(|after| observe::deadline(after.saturating_add(1)))
                                .map_or(i64::MIN, |after| after.saturating_add(1));
                            gone(harness, gap, after, now)
                        }
                        _ => format!("missing at {}", conversation.name),
                    };
                    TranscriptSourceState::FactsOnly {
                        reason,
                        facts: Vec::new(),
                    }
                };
                page_facts(conversation.key, &mut page, turns, before)?;
            }
        }
        Ok(page)
    }
}

struct Conversation {
    key: u64,
    harness: Option<HarnessKind>,
    name: String,
    thread: AgentSessionId,
    located: Result<Located, String>,
}

impl Conversation {
    fn read(&self, cursor: Cursor<'_>) -> Result<Page> {
        if let Cursor::Provider { epoch, token } = cursor {
            let (harness, source) = self.source()?;
            check_epoch(harness, source, epoch)?;
            return match read_page(
                harness,
                &observe::transcript_source(source),
                &observe::transcript_request(Some(token)),
            ) {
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

    fn source(&self) -> Result<(HarnessKind, &Source)> {
        match (&self.located, self.harness) {
            (Ok(Located::Found { source, .. }), Some(harness)) => Ok((harness, source)),
            _ => Err(CursorExpired.into()),
        }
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
            expires_after,
        }
    }

    fn wrap(&self, more: &mut Option<String>, epoch: u64) {
        if let Some(raw) = more {
            *raw = Cursor::Provider { epoch, token: raw }.token(self.key);
        }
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
    let (TranscriptSourceState::FactsOnly { facts, .. }
    | TranscriptSourceState::Unreadable { facts, .. }) = &mut page.source_state
    else {
        unreachable!("turn facts are only used when provider text is unavailable");
    };
    let mut start = end;
    for turn in turns[..end].iter().rev().take(PAGE_ITEMS) {
        let fact = TranscriptTurnFact {
            turn: label(&turn.turn),
            started_at: turn.started_at,
            settled_at: turn.settled_at,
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
        page.window.older = Some(
            Cursor::Facts {
                index: start,
                stamp: digest(&turns[start].turn),
            }
            .token(key),
        );
    }
    Ok(())
}

fn label(s: &str) -> String {
    s[..s.floor_char_boundary(s.len().min(1024))].to_owned()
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

fn check_epoch(harness: HarnessKind, source: &Source, epoch: u64) -> Result<()> {
    if observe::transcript_file_epoch(harness, source).is_some_and(|current| current != epoch) {
        return Err(CursorExpired.into());
    }
    Ok(())
}

fn cursor_error(error: anyhow::Error) -> anyhow::Error {
    if error.is::<loopflow_harness::transcript::page::SourceMissing>()
        || error
            .downcast_ref::<std::io::Error>()
            .is_some_and(|error| error.kind() == std::io::ErrorKind::NotFound)
    {
        CursorExpired.into()
    } else {
        error
    }
}

fn digest(value: impl Hash) -> u64 {
    let mut hash = DefaultHasher::new();
    value.hash(&mut hash);
    hash.finish()
}

#[cfg(test)]
mod tests;
