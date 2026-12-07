//! Extract the uncommitted portion of a held terminal's visible screen.

use std::borrow::Cow;
use std::collections::BTreeSet;
use std::ops::Bound::{Included, Unbounded};
use std::sync::LazyLock;

use loopflow_execution::transport::registry::ObservedScreen;
use regex::Regex;

const MAX_LINES: usize = 8;
const MAX_LINE_BYTES: usize = 512;
const MAX_TOTAL_BYTES: usize = 2048;

// A timer repaint and a different leading spinner glyph leave the row's
// content in place. Keep the original line when it does carry new content.
static ELAPSED: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r" \([0-9]+(?:ms|s|m|h)\b[^()]*\)(?: · .*)?$").expect("elapsed-time label pattern")
});

fn row_content(row: &str) -> Cow<'_, str> {
    let text = row.trim_start_matches(|ch: char| !ch.is_alphanumeric());
    ELAPSED.replace_all(if text.is_empty() { row.trim() } else { text }, "")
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

/// Rows new since `baseline`, which is the screen at the last commit or the
/// first one seen in a turn. A different grid or terminal starts with no tail.
pub fn new_screen_lines(baseline: &ObservedScreen, screen: &ObservedScreen) -> Vec<String> {
    if baseline.terminal != screen.terminal || baseline.size != screen.size {
        return Vec::new();
    }

    let baseline_rows: Vec<_> = baseline.rows.iter().map(|row| plain_row(row)).collect();
    let previous: BTreeSet<_> = baseline_rows
        .iter()
        .map(|row| row_content(row.trim_end()))
        .collect();
    let previous_status: BTreeSet<_> = previous
        .iter()
        .filter_map(|row| status_cells(row))
        .collect();
    let mut result = Vec::new();
    let mut bytes = 0;
    for row in screen.rows.iter().rev() {
        let row = plain_row(row);
        let row = row.trim_end();
        let content = row_content(row);
        // A terminal may repaint the same row a few characters at a time.
        // Compare across the grid: previously seen prose can move when it scrolls.
        if content.is_empty()
            || previous
                .range::<str, _>((Included(content.as_ref()), Unbounded))
                .next()
                .is_some_and(|known| known.starts_with(content.as_ref()))
            || status_cells(&content).is_some_and(|cells| previous_status.contains(&cells))
        {
            continue;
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

#[cfg(test)]
mod tests {
    use std::collections::HashMap;

    use loopflow_model::id::TerminalId;
    use serde::Deserialize;

    use super::*;

    #[derive(Deserialize)]
    struct CapturedScreen {
        rows: Vec<String>,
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
        ] {
            let terminal = TerminalId::new();
            let mut frames: HashMap<String, CapturedScreen> =
                serde_json::from_str(capture).unwrap();
            let mut screen = |phase| ObservedScreen {
                terminal: terminal.clone(),
                size: (34, 100),
                rows: frames.remove(phase).unwrap().rows,
            };
            let before_prose = screen("before_prose");
            let streaming = screen("streaming");
            let committed = screen("committed");
            let tool_started = screen("tool_started");
            let tool_repaint = screen("tool_repaint");
            let tool_finished = screen("tool_finished");

            let prose = new_screen_lines(&before_prose, &streaming);
            assert_eq!(prose.len(), prose_lines, "{prose:?}");
            assert!(prose[0].contains("A sundial uses a shadow"));
            assert!(prose.iter().all(|row| row.chars().count() > 30));
            assert_eq!(new_screen_lines(&committed, &tool_started), tool);
            assert!(new_screen_lines(&tool_started, &tool_started).is_empty());
            assert!(new_screen_lines(&tool_started, &tool_repaint).is_empty());
            assert_eq!(new_screen_lines(&tool_started, &tool_finished), finished);
        }
    }

    #[test]
    fn live_tail_bounds_utf8_and_ignores_a_repaint_of_committed_rows() {
        let terminal = TerminalId::new();
        let baseline = ObservedScreen {
            terminal: terminal.clone(),
            size: (40, 500),
            rows: vec!["• Already committed".to_owned(), "footer".to_owned()],
        };
        let mut screen = ObservedScreen {
            terminal,
            size: baseline.size,
            rows: vec!["footer".to_owned(), "Already comm\u{1b}".to_owned()],
        };
        assert!(new_screen_lines(&baseline, &screen).is_empty());
        screen
            .rows
            .extend((0..10).map(|n| format!("{n}\u{1b} new")));
        let lines = new_screen_lines(&baseline, &screen);
        assert_eq!(lines.len(), MAX_LINES);
        assert_eq!(lines[0], "2 new");
        assert_eq!(lines[7], "9 new");

        screen.rows = (0..10)
            .map(|n| format!("{n}{}", "🍃".repeat(180)))
            .collect();
        let lines = new_screen_lines(&baseline, &screen);
        assert_eq!(lines.len(), 4);
        assert!(lines[0].starts_with('6'));
        assert!(lines
            .iter()
            .all(|line| line.len() <= MAX_LINE_BYTES && line.ends_with('…')));
        assert!(lines.iter().map(String::len).sum::<usize>() <= MAX_TOTAL_BYTES);

        screen.size = (40, 400);
        assert!(new_screen_lines(&baseline, &screen).is_empty());
        screen.size = baseline.size;
        screen.terminal = TerminalId::new();
        assert!(new_screen_lines(&baseline, &screen).is_empty());
    }
}
