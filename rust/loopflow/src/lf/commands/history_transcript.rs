//! Provider retention and Session search.

use std::collections::BTreeSet;
use std::ops::ControlFlow;

use anyhow::Result;
use serde::{Deserialize, Serialize};

use crate::lf::commands::WorkFilter;
use loopflow_execution::machine_records::TranscriptTurn;
use loopflow_execution::session_record::SessionOrigin;
use loopflow_execution::store::ProviderAccountId;
use loopflow_execution::transcript::summary::{summarize, RetentionSummary};
use loopflow_execution::transcript::{threads, Located, RetentionState};
use loopflow_harness::transcript::{self, Source, Turn, TurnItem};
use loopflow_harness::HarnessKind;
use loopflow_model::chat::types::ConversationItem;
use loopflow_storage::sqlite::SqliteStore;

const SNIPPET_CHARS: usize = 80;

fn now() -> i64 {
    time::OffsetDateTime::now_utc().unix_timestamp()
}

fn read_only_store() -> Result<Option<SqliteStore>> {
    let database = loopflow_execution::store::database_path_from_env()?;
    if !database.exists() {
        return Ok(None);
    }
    Ok(Some(SqliteStore::open_read_only(
        &database,
        loopflow_execution::store::token_key::encryption_key,
    )?))
}

/// A Unix time as `YYYY-MM-DD HH:MM UTC`.
fn minute(at: i64) -> String {
    time::OffsetDateTime::from_unix_timestamp(at)
        .map(|at| format!("{} {:02}:{:02} UTC", at.date(), at.hour(), at.minute()))
        .unwrap_or_else(|_| at.to_string())
}

fn clip(text: &str, chars: usize) -> String {
    let line = text.split_whitespace().collect::<Vec<_>>().join(" ");
    match line.char_indices().nth(chars) {
        Some((at, _)) => format!("{}…", &line[..at]),
        None => line,
    }
}

// -- lf machine doctor --retention --

pub fn retention(json: bool) -> Result<()> {
    let Some(summary) = retention_summary()? else {
        println!("No Sessions recorded.");
        return Ok(());
    };
    if json {
        println!("{}", serde_json::to_string_pretty(&summary)?);
    } else {
        print!("{}", render_retention(&summary));
    }
    Ok(())
}

/// What `lf machine doctor --retention` reports; `None` without a store.
pub(crate) fn retention_summary() -> Result<Option<RetentionSummary>> {
    read_only_store()?
        .map(|store| summarize(&store, now()))
        .transpose()
}

fn render_retention(summary: &RetentionSummary) -> String {
    if summary.sessions == 0 {
        return "No Sessions recorded.\n".into();
    }
    let mut out = String::new();
    for harness in &summary.harnesses {
        let mut line = format!(
            "{:<9}{} readable · {} facts only",
            harness.harness, harness.provider, harness.facts
        );
        if harness.unknown > 0 {
            line.push_str(&format!(" · {} not checked", harness.unknown));
        }
        match harness.next_expiry {
            Some(after) => line.push_str(&format!(
                " · next removal after {}",
                transcript::date(after)
            )),
            None if HarnessKind::parse(&harness.harness).is_some_and(|kind| {
                transcript::ExpiryPolicy::read(kind, None)
                    .after(0)
                    .is_some()
            }) => {}
            None => line.push_str(" · no provider expiry"),
        }
        out.push_str(&line);
        out.push('\n');
    }
    out.push_str("\nBy account and age\n");
    let width = summary
        .groups
        .iter()
        .map(|group| account_name(group.account.as_ref()).len())
        .max()
        .unwrap_or(0)
        + 2;
    for group in &summary.groups {
        let state = match group.state {
            RetentionState::Provider => "readable",
            RetentionState::Facts => "facts only",
            RetentionState::Unknown => "not checked",
        };
        out.push_str(&format!(
            "  {:<9}{:<width$}{:<8}{:<12}{}\n",
            group.harness,
            account_name(group.account.as_ref()),
            group.age.label(),
            state,
            group.sessions
        ));
    }
    out.push_str(&format!(
        "\nExpiring in the next 7 days: {}\n",
        summary.expiring_within_week
    ));
    for expiring in &summary.next_expiries {
        out.push_str(&format!(
            "  after {}  {}  {} {}\n",
            transcript::date(expiring.after),
            expiring.session_id,
            expiring.harness,
            clip(&expiring.title, 60)
        ));
    }
    out.push_str("\nHomes\n");
    for home in &summary.homes {
        out.push_str(&format!(
            "  {} {} · {} transcripts · {}\n",
            home.harness,
            home.home,
            home.transcripts,
            home.policy.describe()
        ));
    }
    out
}

fn account_name(account: Option<&ProviderAccountId>) -> &str {
    account.map_or("native", ProviderAccountId::as_str)
}

// -- lf session search --

/// `lf session search TEXT --json`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SearchResults {
    pub query: String,
    pub since: i64,
    pub scanned_bytes: u64,
    pub hits: Vec<SearchHit>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SearchHit {
    #[serde(deserialize_with = "Option::deserialize")]
    pub origin: Option<SessionOrigin>,
    pub session_id: String,
    pub harness: String,
    pub agent_session: String,
    pub at: Option<i64>,
    pub snippet: String,
}

struct TranscriptSearch {
    results: SearchResults,
    needle: String,
    prefilter: regex::bytes::Regex,
    limit: usize,
}

impl TranscriptSearch {
    fn scan(&mut self, bytes: &[u8]) -> bool {
        self.results.scanned_bytes += bytes.len() as u64;
        self.prefilter.is_match(bytes)
    }

    fn read_turn(
        &mut self,
        session: &str,
        origin: Option<&SessionOrigin>,
        harness: &str,
        thread: &str,
        turn: &Turn,
    ) -> ControlFlow<()> {
        for text in texts(turn) {
            if let Some(snippet) = snippet(text, &self.needle) {
                self.results.hits.push(SearchHit {
                    session_id: session.into(),
                    origin: origin.cloned(),
                    harness: harness.into(),
                    agent_session: thread.into(),
                    at: turn.at(),
                    snippet,
                });
                if self.results.hits.len() == self.limit {
                    return ControlFlow::Break(());
                }
            }
        }
        ControlFlow::Continue(())
    }

    fn read(&mut self, store: &SqliteStore, filter: WorkFilter) -> Result<()> {
        if self.limit == 0 {
            return Ok(());
        }
        use loopflow_storage::sqlite::sessions::HistorySelection;
        let work = super::session_history::work_scope(store, filter)?;
        let pending = store.pending_inputs(
            filter.wave,
            filter.project,
            filter.task,
            None,
            (self.results.since, false, None),
            work.as_ref()
                .map_or(HistorySelection::Local, HistorySelection::LocalWork),
        )?;
        let sessions: BTreeSet<_> = pending
            .inputs
            .into_iter()
            .map(|input| input.session_id)
            .collect();
        for session in sessions {
            for thread in threads(store, &session)? {
                let Ok((harness, Located::Found { source, .. })) = thread.located else {
                    continue;
                };
                if let Source::File(path) = &source {
                    let Ok(bytes) = std::fs::read(path) else {
                        continue;
                    };
                    if !self.scan(&bytes) {
                        continue;
                    }
                }
                let Ok(turns) = transcript::read(harness, &source) else {
                    continue;
                };
                for turn in &turns {
                    if self
                        .read_turn(
                            &session,
                            None,
                            harness.as_str(),
                            thread.facts.thread.as_str(),
                            turn,
                        )
                        .is_break()
                    {
                        return Ok(());
                    }
                }
            }
        }

        let local_hits = self.results.hits.len();
        store.visit_copied_transcripts(
            self.results.since,
            filter.wave,
            filter.project,
            filter.task,
            work.as_ref(),
            |machine_id, bytes| {
                if !self.scan(bytes) {
                    return Ok(ControlFlow::Continue(()));
                }
                let row: TranscriptTurn = serde_json::from_slice(bytes)?;
                Ok(self.read_turn(
                    &row.session_id,
                    Some(&SessionOrigin {
                        machine_id,
                        label: None,
                    }),
                    &row.harness,
                    &row.thread,
                    &row.turn,
                ))
            },
        )?;
        if self.results.hits.len() > local_hits {
            let labels = loopflow_execution::store::machines::origin_labels(store)?;
            for origin in self.results.hits[local_hits..]
                .iter_mut()
                .filter_map(|hit| hit.origin.as_mut())
            {
                origin.label = labels.get(&origin.machine_id).cloned();
            }
        }
        Ok(())
    }
}

pub(crate) fn search(
    query: &str,
    since: &str,
    filter: WorkFilter,
    limit: usize,
    json: bool,
) -> Result<()> {
    anyhow::ensure!(!query.trim().is_empty(), "Search text is empty");
    let since = loopflow_execution::output::parse_since(since, time::OffsetDateTime::now_utc())?
        .unix_timestamp();
    // Search a literal that survives JSON quoting before decoding the full text.
    let literal = query
        .split(|c: char| c.is_control() || c == '"' || c == '\\')
        .max_by_key(|part| part.len())
        .unwrap_or_default();
    let mut search = TranscriptSearch {
        results: SearchResults {
            query: query.into(),
            since,
            scanned_bytes: 0,
            hits: Vec::new(),
        },
        needle: query.to_lowercase(),
        prefilter: regex::bytes::RegexBuilder::new(&regex::escape(literal))
            .case_insensitive(true)
            .build()?,
        limit,
    };
    if let Some(store) = read_only_store()? {
        search.read(&store, filter)?;
    }
    let results = search.results;
    if json {
        println!("{}", serde_json::to_string_pretty(&results)?);
        return Ok(());
    }
    for hit in &results.hits {
        println!(
            "{}{} · {} · {}",
            hit.session_id,
            hit.origin
                .as_ref()
                .map(|origin| format!(" · from {}", origin.name()))
                .unwrap_or_default(),
            hit.at.map(minute).unwrap_or_else(|| "unknown time".into()),
            hit.snippet
        );
    }
    if results.hits.is_empty() {
        println!("No matches.");
    }
    println!(
        "Scanned {:.1} MB of transcripts",
        results.scanned_bytes as f64 / 1_000_000.0
    );
    Ok(())
}

/// The searchable text of a turn: its requests, messages and tool calls.
fn texts(turn: &Turn) -> Vec<&str> {
    let mut texts = Vec::new();
    for item in &turn.items {
        match item {
            TurnItem::Request(request) => texts.push(request.text.as_str()),
            TurnItem::Agent(
                ConversationItem::Message { text, .. } | ConversationItem::Thought { text, .. },
            ) => texts.push(text),
            TurnItem::Agent(ConversationItem::Tool { output, .. }) => {
                texts.extend(output.as_deref());
            }
            TurnItem::Agent(_) => {}
        }
    }
    texts
}

/// The words around the first match of `needle` (already lowercase).
fn snippet(text: &str, needle: &str) -> Option<String> {
    let lower = text.to_lowercase();
    let at = lower.find(needle)?;
    // Lowercasing can change byte lengths; fall back to the whole text then.
    let at = if lower.len() == text.len() && text.is_char_boundary(at) {
        at
    } else {
        0
    };
    let start = text[..at]
        .char_indices()
        .rev()
        .nth(SNIPPET_CHARS / 2)
        .map_or(0, |(index, _)| index);
    let snippet = clip(&text[start..], SNIPPET_CHARS);
    Some(if start > 0 {
        format!("…{snippet}")
    } else {
        snippet
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_snippet_centers_on_the_match_and_ignores_case() {
        let text = format!(
            "{} the cleanupPeriodDays setting {}",
            "a ".repeat(100),
            "b ".repeat(100)
        );
        let found = snippet(&text, "cleanupperioddays").unwrap();
        assert!(found.starts_with('…') && found.contains("cleanupPeriodDays"));
        assert!(snippet("nothing here", "absent").is_none());
    }
}
