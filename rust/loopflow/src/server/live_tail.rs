//! Share an ephemeral preview of the uncommitted portion of a held screen.

use std::borrow::Cow;
use std::collections::{BTreeSet, HashMap};
use std::ops::Bound::{Included, Unbounded};
use std::sync::{Arc, LazyLock, Mutex};

use loopflow_execution::engine::{Error, ErrorCode};
use loopflow_execution::observe::{Cache, FactWatcher};
use loopflow_execution::transport::registry::{ObservedScreen, Registry, ScreenWatch};
use loopflow_model::contract::{SessionLiveTail, TranscriptItemContent, TranscriptTurn};
use loopflow_model::id::{LfSessionId, TerminalId};
use loopflow_model::revisions::StoreRevisions;
use regex::Regex;
use sha2::{Digest, Sha256};
use tokio::sync::{watch, Notify};

use super::service::{lock, unavailable};

type Reading = Option<Result<SessionLiveTail, Error>>;

#[derive(Default)]
pub(super) struct LiveTailStore {
    entries: Mutex<HashMap<LfSessionId, watch::Sender<Reading>>>,
}

impl std::fmt::Debug for LiveTailStore {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("LiveTailStore")
            .field("sessions", &lock(&self.entries).len())
            .finish()
    }
}

impl LiveTailStore {
    pub(super) fn subscribe(
        self: &Arc<Self>,
        session: LfSessionId,
        terminals: Option<Arc<Registry>>,
    ) -> watch::Receiver<Reading> {
        let mut entries = lock(&self.entries);
        if let Some(sender) = entries.get(&session).filter(|tx| tx.receiver_count() != 0) {
            return sender.subscribe();
        }
        let (sender, receiver) = watch::channel(None);
        entries.insert(session.clone(), sender.clone());
        let entries = Arc::downgrade(self);
        tokio::spawn(async move {
            let result = tokio::select! {
                biased;
                _ = sender.closed() => Ok(()),
                result = observe(&session, terminals.as_deref(), &sender) => result,
            };
            if let Err(error) = result {
                sender.send_replace(Some(Err(unavailable(error))));
            }
            if let Some(store) = entries.upgrade() {
                let mut entries = lock(&store.entries);
                if entries
                    .get(&session)
                    .is_some_and(|tx| tx.same_channel(&sender))
                {
                    entries.remove(&session);
                }
            }
        });
        receiver
    }

    pub(super) fn read(
        &self,
        session: &LfSessionId,
        terminals: Option<&Registry>,
    ) -> Result<SessionLiveTail, Error> {
        let current = lock(&self.entries)
            .get(session)
            .filter(|sender| sender.receiver_count() != 0)
            .and_then(|sender| sender.borrow().clone());
        if let Some(current) = current {
            return current;
        }
        let transcript_anchor = match (read_turn(session)?, terminals) {
            (Some(turn), Some(registry)) => {
                let screen = tokio::runtime::Handle::current()
                    .block_on(registry.observe_session(session))
                    .map_err(unavailable)?
                    .snapshot();
                screen
                    .map(|_| transcript_anchor(&turn))
                    .transpose()
                    .map_err(unavailable)?
            }
            _ => None,
        };
        Ok(SessionLiveTail {
            session_id: session.clone(),
            lines: transcript_anchor.as_ref().map(|_| Vec::new()),
            transcript_anchor,
        })
    }
}

async fn observe(
    session: &LfSessionId,
    terminals: Option<&Registry>,
    sender: &watch::Sender<Reading>,
) -> anyhow::Result<()> {
    use loopflow_execution::store::database_path_from_env;

    let mut revisions = tokio::task::spawn_blocking(move || {
        Ok::<_, anyhow::Error>(loopflow_execution::read_stream::watch_revisions(
            &database_path_from_env()?,
        ))
    })
    .await??;
    let wake = Arc::new(Notify::new());
    let watcher: Arc<dyn FactWatcher> = wake.clone();
    let cache = Cache::shared();
    let mut screen = match terminals {
        Some(registry) => Some(registry.observe_session(session).await?),
        None => None,
    };
    let mut preview = Preview::default();
    let turn_revision = |r: StoreRevisions| (r.sessions, r.history);
    loop {
        let seen = revisions.borrow_and_update().map(turn_revision);
        let turn_changed = |next: &Option<StoreRevisions>| next.map(turn_revision) != seen;
        let id = session.clone();
        let cache = cache.clone();
        let watcher = Arc::downgrade(&watcher);
        let (turn, dependencies) = tokio::task::spawn_blocking(move || {
            loopflow_execution::journal::request::isolate(|| {
                cache.capture_for(watcher, || read_turn(&id))
            })
        })
        .await?;
        match turn {
            Ok(turn) => preview.set_turn(turn)?,
            Err(error) if sender.borrow().is_none() || error.code == ErrorCode::NotFound => {
                sender.send_replace(Some(Err(error)));
                return Ok(());
            }
            Err(error) => {
                tracing::warn!(%session, code = %error.code, "Could not refresh live tail turn");
                preview.set_turn(None)?;
            }
        }
        loop {
            if dependencies.changed() || turn_changed(&revisions.borrow()) {
                break;
            }
            let lines = preview.lines(screen.as_mut().and_then(ScreenWatch::snapshot));
            let anchor = lines.as_ref().and(preview.anchor.as_ref());
            sender.send_if_modified(|previous| {
                if matches!(previous, Some(Ok(tail)) if tail.lines == lines && tail.transcript_anchor.as_ref() == anchor) {
                    return false;
                }
                *previous = Some(Ok(SessionLiveTail {
                    session_id: session.clone(),
                    lines,
                    transcript_anchor: anchor.cloned(),
                }));
                true
            });
            tokio::select! {
                biased;
                changed = revisions.wait_for(turn_changed) => { changed?; break; }
                _ = wake.notified() => break,
                changed = async {
                    match &mut screen {
                        Some(screen) => screen.changed().await,
                        None => std::future::pending().await,
                    }
                } => { changed?; }
            }
        }
    }
}

fn read_turn(session: &LfSessionId) -> Result<Option<TranscriptTurn>, Error> {
    use loopflow_execution::store::read_existing_registry;
    use loopflow_execution::transcript::session_running_turn;

    let store = read_existing_registry()
        .map_err(unavailable)?
        .ok_or_else(|| {
            Error::new(
                ErrorCode::NotFound,
                "No record of this Session on this Machine",
            )
        })?;
    let _snapshot = store.sqlite.read_snapshot().map_err(unavailable)?;
    session_running_turn(&store.sqlite, session.as_str()).map_err(unavailable)
}

#[derive(Default)]
struct Preview {
    turn: Option<TranscriptTurn>,
    anchor: Option<String>,
    baseline: Baseline,
    committed: Vec<String>,
}

#[derive(Default)]
enum Baseline {
    #[default]
    Joining,
    Pending,
    Screen(ScreenBaseline),
    Interrupted,
}

impl Preview {
    fn set_turn(&mut self, turn: Option<TranscriptTurn>) -> anyhow::Result<()> {
        if self.turn == turn {
            return Ok(());
        }
        self.anchor = turn.as_ref().map(transcript_anchor).transpose()?;
        if self.turn.is_some() || turn.is_none() {
            self.baseline = Baseline::Pending;
        }
        self.committed = turn
            .iter()
            .flat_map(|turn| &turn.items)
            .filter_map(|item| {
                let text = match &item.content {
                    TranscriptItemContent::Request { body, .. }
                    | TranscriptItemContent::Message { body, .. }
                    | TranscriptItemContent::Thought { body } => Some(body),
                    TranscriptItemContent::Tool { output, .. } => output.as_ref(),
                    _ => None,
                }?;
                Some(normalize_whitespace(&text.text))
            })
            .collect();
        self.turn = turn;
        Ok(())
    }

    fn lines(&mut self, screen: Option<Arc<ObservedScreen>>) -> Option<Vec<String>> {
        if self.turn.is_none() {
            self.baseline = Baseline::Pending;
            return None;
        }
        let Some(screen) = screen else {
            if matches!(self.baseline, Baseline::Screen(_)) {
                self.baseline = Baseline::Interrupted;
            }
            return None;
        };
        match &self.baseline {
            // A Chat → TUI → Chat switch can drop the last observer before
            // the resize. A new observer cannot tell whether the repaint ended.
            Baseline::Joining if screen.grid_revision != 0 => self.baseline = Baseline::Interrupted,
            Baseline::Joining | Baseline::Pending => {
                self.baseline = Baseline::Screen(ScreenBaseline::new(&screen))
            }
            Baseline::Screen(baseline)
                if baseline.terminal == screen.terminal
                    && baseline.grid_revision == screen.grid_revision =>
            {
                return Some(baseline.new_lines(&screen, &self.committed));
            }
            // Rewrapping can arrive over several frames and look like new output.
            // Wait for the transcript to advance before comparing rows again.
            Baseline::Screen(_) => self.baseline = Baseline::Interrupted,
            Baseline::Interrupted => {}
        }
        Some(Vec::new())
    }
}

// Match the client's sorted JSON encoding of the canonical wire turn. Hash
// the content as well as the item keys: a running tool can update in place.
fn transcript_anchor(turn: &TranscriptTurn) -> serde_json::Result<String> {
    let mut sorted = serde_json::to_value(turn)?;
    sorted.sort_all_objects();
    Ok(format!(
        "{:x}",
        Sha256::digest(serde_json::to_vec(&sorted)?)
    ))
}

fn normalize_whitespace(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

const MAX_LINES: usize = 8;
const MAX_LINE_BYTES: usize = 512;
const MAX_TOTAL_BYTES: usize = 2048;

// A timer repaint and a different leading spinner glyph leave the row's
// content in place. Keep the original line when it does carry new content.
static ELAPSED: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r" \([0-9]+(?:ms|s|m|h)\b[^()]*\)(?: · .*)?$|^Elapsed [0-9]+(?:\.[0-9]+)?s$")
        .expect("elapsed-time label pattern")
});

fn row_content(row: &str) -> Option<Cow<'_, str>> {
    let row = row.trim_start();
    // These status rows repaint even when the transcript area stays still.
    let activity = row.strip_prefix("── ").unwrap_or(row);
    if activity.starts_with(|ch| ('\u{2800}'..='\u{28ff}').contains(&ch))
        || row.starts_with("▸ Thought for ")
        || row == "+ Thought"
        || row.starts_with("+ Thought · ")
        || (row.starts_with('┃') && row.ends_with(" Writing command…"))
        || row.ends_with("  ctrl+p commands")
        || row == "Press ctrl+b to move running work to the background"
        || row.split_once("    ").is_some_and(|(usage, model)| {
            usage.ends_with(" (auto)")
                && model.trim_start().starts_with('(')
                && model.contains(" • ")
        })
    {
        return None;
    }
    let text = row.trim_start_matches(|ch: char| !ch.is_alphanumeric());
    Some(ELAPSED.replace_all(if text.is_empty() { row } else { text }, ""))
}

fn plain_row(row: &str) -> Cow<'_, str> {
    if row.chars().any(char::is_control) {
        return Cow::Owned(row.chars().filter(|ch| !ch.is_control()).collect());
    }
    Cow::Borrowed(row)
}

// A padded status bar can change its key hint as the application switches
// modes, while the label on the left and the cell on the right stay put.
fn status_cells(row: &str) -> Option<(&str, &str)> {
    let (left, right) = row.split_once("    ")?;
    let (label, _) = left.split_once(" · ")?;
    Some((label, right.trim_start()))
}

// OpenCode's wide layout splices prose and sidebar text onto the same VT rows.
fn has_sidebar(screen: &ObservedScreen) -> bool {
    screen.rows.iter().any(|row| {
        row.split_once("  ctrl+p commands    ")
            .is_some_and(|(_, side)| !side.trim().is_empty())
    })
}

struct ScreenBaseline {
    terminal: TerminalId,
    grid_revision: u64,
    has_sidebar: bool,
    rows: BTreeSet<String>,
    status: Vec<(String, String)>,
}

impl ScreenBaseline {
    fn new(screen: &ObservedScreen) -> Self {
        let rows: BTreeSet<_> = screen
            .rows
            .iter()
            .filter_map(|row| row_content(plain_row(row).trim_end()).map(Cow::into_owned))
            .collect();
        let status = rows
            .iter()
            .filter_map(|row| status_cells(row))
            .map(|(label, right)| (label.to_owned(), right.to_owned()))
            .collect();
        Self {
            terminal: screen.terminal.clone(),
            grid_revision: screen.grid_revision,
            has_sidebar: has_sidebar(screen),
            rows,
            status,
        }
    }

    // A repaint can shorten a row, move it, or change the hint between status cells.
    fn contains(&self, content: &str) -> bool {
        self.rows
            .range::<str, _>((Included(content), Unbounded))
            .next()
            .is_some_and(|row| row.starts_with(content))
            || status_cells(content).is_some_and(|(label, right)| {
                self.status.iter().any(|(l, r)| l == label && r == right)
            })
    }

    fn new_lines(&self, screen: &ObservedScreen, committed: &[String]) -> Vec<String> {
        if self.has_sidebar || has_sidebar(screen) {
            return Vec::new();
        }
        let mut result = Vec::new();
        let mut bytes = 0;
        for row in screen.rows.iter().rev() {
            let row = plain_row(row);
            let row = row.trim_end();
            let Some(content) = row_content(row) else {
                continue;
            };
            if content.is_empty() || self.contains(&content) {
                continue;
            }
            // The provider can flush before the PTY delivers (or finishes
            // drawing) those rows. Match visible fragments against the bounded
            // canonical turn so a late repaint cannot revive the committed prose.
            if !committed.is_empty() {
                let fragment = normalize_whitespace(&content);
                if committed.iter().any(|body| body.contains(&fragment)) {
                    continue;
                }
            }
            let clipped = if row.len() > MAX_LINE_BYTES {
                const MORE: &str = "…";
                let end = row.floor_char_boundary(MAX_LINE_BYTES - MORE.len());
                format!("{}{MORE}", &row[..end])
            } else {
                row.to_owned()
            };
            bytes += clipped.len();
            if bytes > MAX_TOTAL_BYTES {
                break;
            }
            result.push(clipped);
            if result.len() == MAX_LINES {
                break;
            }
        }
        result.reverse();
        result
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;

    use serde::Deserialize;

    use super::*;

    #[derive(Deserialize)]
    struct CapturedScreen {
        size: Option<(u16, u16)>,
        rows: Vec<String>,
    }

    fn captured_screens(capture: &str) -> impl FnMut(&str) -> ObservedScreen {
        let terminal = TerminalId::new();
        let mut grid = None;
        let mut frames: HashMap<String, CapturedScreen> = serde_json::from_str(capture).unwrap();
        move |phase| {
            let frame = frames.remove(phase).unwrap();
            let size = frame.size.unwrap_or((34, 100));
            ObservedScreen {
                terminal: terminal.clone(),
                size,
                grid_revision: u64::from(*grid.get_or_insert(size) != size),
                rows: frame.rows,
            }
        }
    }

    #[test]
    fn live_tail_anchor_matches_the_shared_canonical_turn_fixture() {
        let pages: serde_json::Value = serde_json::from_str(include_str!(
            "../../../../tests/fixtures/dto/session_transcript.json"
        ))
        .unwrap();
        let wire: serde_json::Value = serde_json::from_str(include_str!(
            "../../../../tests/fixtures/dto/session_live_tail.json"
        ))
        .unwrap();
        let turn = serde_json::from_value(
            pages["pages"][1]["conversation"]["content"]["turns"][0].clone(),
        )
        .unwrap();
        assert_eq!(
            transcript_anchor(&turn).unwrap(),
            wire["active"]["transcript_anchor"].as_str().unwrap()
        );
    }

    #[test]
    fn live_tail_extracts_prose_and_tool_updates_from_held_harness_captures() {
        for (capture, prose_lines, tool, finished) in [
            (
                include_str!("../../tests/fixtures/live_tail/claude.json"),
                4,
                &["⏺ Bash(/bin/sleep 6)", "  ⎿ \u{a0}Running…"][..],
                &["  ⎿ \u{a0}(No output)"][..],
            ),
            (
                include_str!("../../tests/fixtures/live_tail/codex.json"),
                6,
                &["• Running /bin/sleep 6"][..],
                &["• Ran /bin/sleep 6", "  └ (no output)"][..],
            ),
            (
                include_str!("../../tests/fixtures/live_tail/antigravity.json"),
                4,
                &["○ Running (/bin/sleep 9) (ctrl+o to expand)"][..],
                &["● Ran (/bin/sleep 9) (ctrl+o to expand)"][..],
            ),
            (
                include_str!("../../tests/fixtures/live_tail/opencode.json"),
                5,
                &["  ┃  ⠋ sleep 9"][..],
                &["  ┃  (no output)"][..],
            ),
            (
                include_str!("../../tests/fixtures/live_tail/pi.json"),
                2,
                &[" $ /bin/sleep 9 (timeout 15s)"][..],
                &[" (no output)", " Took 9.1s"][..],
            ),
        ] {
            let mut screen = captured_screens(capture);
            let before_prose = ScreenBaseline::new(&screen("before_prose"));
            let streaming = screen("streaming");
            let committed = ScreenBaseline::new(&screen("committed"));
            let tool_started = screen("tool_started");
            let tool_repaint = screen("tool_repaint");
            let tool_finished = screen("tool_finished");

            let prose = before_prose.new_lines(&streaming, &[]);
            assert_eq!(prose.len(), prose_lines, "{prose:?}");
            assert!(prose[0].contains("A sundial uses a shadow"));
            assert!(prose.iter().all(|row| row.chars().count() > 30));
            assert_eq!(committed.new_lines(&tool_started, &[]), tool);
            let baseline = ScreenBaseline::new(&tool_started);
            assert!(baseline.new_lines(&tool_started, &[]).is_empty());
            assert!(baseline.new_lines(&tool_repaint, &[]).is_empty());
            assert_eq!(baseline.new_lines(&tool_finished, &[]), finished);
        }
    }

    #[test]
    fn live_tail_omits_wide_opencode_rows_shared_with_the_sidebar() {
        let mut screen =
            captured_screens(include_str!("../../tests/fixtures/live_tail/opencode.json"));
        let before = ScreenBaseline::new(&screen("wide_before"));
        for phase in ["wide_streaming", "wide_tool_started", "wide_tool_finished"] {
            assert!(before.new_lines(&screen(phase), &[]).is_empty());
        }
    }

    #[test]
    fn live_tail_waits_for_a_canonical_advance_through_real_resize_repaints() {
        let fixture: serde_json::Value = serde_json::from_str(include_str!(
            "../../../../tests/fixtures/dto/session_transcript.json"
        ))
        .unwrap();
        let turn: TranscriptTurn = serde_json::from_value(
            fixture["pages"][1]["conversation"]["content"]["turns"][0].clone(),
        )
        .unwrap();
        for (capture, phases) in [
            (
                include_str!("../../tests/fixtures/live_tail/claude_resize.json"),
                &["resized", "repaint", "later"][..],
            ),
            (
                include_str!("../../tests/fixtures/live_tail/codex_resize.json"),
                &["resized", "cleared", "repaint", "later"][..],
            ),
        ] {
            let mut screen = captured_screens(capture);
            let mut preview = Preview::default();
            preview.set_turn(Some(turn.clone())).unwrap();
            let mut joined_during_resize = Preview::default();
            joined_during_resize.set_turn(Some(turn.clone())).unwrap();
            let wide = Arc::new(screen("before_resize"));
            assert_eq!(preview.lines(Some(wide.clone())), Some(vec![]));
            let mut last = wide.clone();
            for phase in phases {
                last = Arc::new(screen(phase));
                assert_ne!(last.grid_revision, wide.grid_revision);
                assert_eq!(preview.lines(Some(last.clone())), Some(vec![]), "{phase}");
                assert_eq!(
                    joined_during_resize.lines(Some(last.clone())),
                    Some(vec![]),
                    "{phase} after Chat rejoined"
                );
            }
            // Even a later screen on the original grid cannot revive that baseline.
            assert_eq!(preview.lines(Some(wide)), Some(vec![]));
            assert_eq!(preview.lines(None), None);
            let mut advanced = turn.clone();
            advanced.provenance =
                Some(loopflow_model::contract::TranscriptTurnProvenance::Continued {});
            preview.set_turn(Some(advanced)).unwrap();
            assert_eq!(preview.lines(Some(last.clone())), Some(vec![]));
            let mut rows = last.rows.clone();
            rows.push("Fresh output".into());
            let fresh = Arc::new(ObservedScreen {
                terminal: last.terminal.clone(),
                size: last.size,
                grid_revision: last.grid_revision,
                rows,
            });
            assert_eq!(
                preview.lines(Some(fresh)),
                Some(vec!["Fresh output".into()])
            );
        }
    }

    #[test]
    fn live_tail_bounds_utf8_and_ignores_a_repaint_of_committed_rows() {
        let terminal = TerminalId::new();
        let baseline = ObservedScreen {
            terminal: terminal.clone(),
            size: (40, 500),
            grid_revision: 0,
            rows: vec!["• Already committed".to_owned(), "footer".to_owned()],
        };
        let mut screen = ObservedScreen {
            terminal,
            size: baseline.size,
            grid_revision: baseline.grid_revision,
            rows: vec!["footer".to_owned(), "Already comm\u{1b}".to_owned()],
        };
        let baseline = ScreenBaseline::new(&baseline);
        assert!(baseline.new_lines(&screen, &[]).is_empty());
        screen
            .rows
            .extend((0..10).map(|n| format!("{n}\u{1b} new")));
        let lines = baseline.new_lines(&screen, &[]);
        assert_eq!(lines.len(), MAX_LINES);
        assert_eq!(lines[0], "2 new");
        assert_eq!(lines[7], "9 new");

        screen.rows = (0..10)
            .map(|n| format!("{n}{}", "🍃".repeat(180)))
            .collect();
        let lines = baseline.new_lines(&screen, &[]);
        assert_eq!(lines.len(), 4);
        assert!(lines[0].starts_with('6'));
        assert!(lines
            .iter()
            .all(|line| line.len() <= MAX_LINE_BYTES && line.ends_with('…')));
        assert!(lines.iter().map(String::len).sum::<usize>() <= MAX_TOTAL_BYTES);
    }
}
