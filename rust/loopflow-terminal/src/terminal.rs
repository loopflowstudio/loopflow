use std::collections::VecDeque;
use std::io::Write;

use loopflow_model::program_status::{Records, State};

use crate::modes::Modes;
use crate::repaint;
use crate::scanner::{number, osc, Event, Scanner};
use crate::status;

const RING_CAPACITY: usize = 2 * 1024 * 1024;
pub const EXIT_SNAPSHOT_BYTES: usize = 256 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[non_exhaustive]
pub enum Start {
    #[default]
    Origin,
    Tracked,
    Unknown,
}

#[derive(Debug, Clone, Default)]
struct Tail {
    scanner: Scanner<64>,
    modes: Modes,
    origin: Start,
}

impl Tail {
    fn advance(&mut self, byte: u8) {
        if self.origin == Start::Origin {
            self.origin = Start::Tracked;
        }
        let event = self.scanner.scan(byte);
        self.modes.observe(event, &self.scanner);
    }
}

#[derive(Debug)]
pub struct Terminal {
    ring: VecDeque<u8>,
    tail: Tail,
    head: Scanner<4096>,
    modes: Modes,
    rows: u16,
    lines: u16,
    received_output: bool,
    metadata: Metadata,
}

#[derive(Debug)]
struct Metadata {
    title: Option<String>,
    cwd: Option<String>,
    resume: Option<String>,
    status: Records,
}

impl Default for Metadata {
    fn default() -> Self {
        Self {
            title: None,
            cwd: None,
            resume: None,
            status: Records {
                seen: false,
                records: Vec::new(),
            },
        }
    }
}

impl Terminal {
    pub fn new(rows: u16) -> Self {
        Self {
            ring: VecDeque::new(),
            tail: Tail::default(),
            head: Scanner::default(),
            modes: Modes::default(),
            rows,
            lines: 0,
            received_output: false,
            metadata: Metadata::default(),
        }
    }

    pub fn resize(&mut self, rows: u16) {
        self.rows = rows;
    }

    pub fn at_ground(&self) -> bool {
        self.head.len == 0
    }

    pub fn wrapped(&self) -> bool {
        self.start() != Start::Origin
    }

    pub fn start(&self) -> Start {
        self.tail.origin
    }

    pub fn restart_at_gap(&mut self) {
        self.ring.clear();
        self.tail = Tail {
            origin: Start::Unknown,
            ..Tail::default()
        };
        self.head = Scanner::default();
        self.modes = Modes::default();
        self.lines = 0;
    }

    pub fn focus_reporting(&self) -> bool {
        self.modes.dec(1004) == Some(true)
    }

    pub fn modes(&self) -> &Modes {
        &self.modes
    }

    pub fn title(&self) -> Option<&str> {
        self.metadata.title.as_deref()
    }

    pub fn cwd(&self) -> Option<&str> {
        self.metadata.cwd.as_deref()
    }

    pub fn osc7577(&self) -> Option<&str> {
        self.metadata.resume.as_deref()
    }

    pub fn program_status(&self) -> &Records {
        &self.metadata.status
    }

    pub fn acknowledge_results(&mut self) {
        self.metadata
            .status
            .records
            .retain(|report| !matches!(report.state, State::Done | State::Error));
    }

    pub fn write(&mut self, bytes: &[u8], detached: bool) -> Vec<u8> {
        let mut replies = Vec::new();
        self.received_output |= !bytes.is_empty();
        for &byte in bytes {
            while self.ring.len() == RING_CAPACITY
                || (!self.ring.is_empty() && self.tail.scanner.len != 0)
            {
                self.tail
                    .advance(self.ring.pop_front().expect("ring has bytes"));
            }
            if self.tail.scanner.len == 0 {
                self.ring.push_back(byte);
            } else {
                // An unfinished control string filled the entire ring.
                self.tail.advance(byte);
            }
            let event = self.head.scan(byte);
            self.observe(event, byte, detached, &mut replies);
        }
        replies
    }

    /// Apply generated OSC reports without disturbing the raw PTY stream.
    pub fn observe_aside(&mut self, bytes: &[u8]) {
        let mut scanner = Scanner::<4096>::default();
        for &byte in bytes {
            if let Event::Osc(_) = scanner.scan(byte) {
                if let Some((code, payload)) = scanner.data().and_then(osc) {
                    self.metadata.observe(code, payload);
                }
            }
        }
    }

    fn observe(&mut self, event: Event, byte: u8, detached: bool, replies: &mut Vec<u8>) {
        match event {
            Event::Pending | Event::Discard => {}
            Event::Text if byte == b'\n' => self.lines = self.lines.saturating_add(1),
            Event::Text => {}
            Event::Escape(b'c') if self.head.finished == 2 => {
                self.lines = 0;
                let seen = self.metadata.status.seen;
                self.metadata = Metadata::default();
                self.metadata.status.seen = seen;
                self.modes = Modes::default();
            }
            Event::Csi(final_byte) => {
                let before = self.modes.alternate_screen();
                self.modes.observe(event, &self.head);
                let data = self.head.data();
                if before != self.modes.alternate_screen()
                    || (final_byte == b'J' && matches!(data, Some(b"2" | b"3")))
                {
                    self.lines = 0;
                }
                if detached {
                    if let Some(data) = data {
                        self.csi_reply(final_byte, data, replies);
                    }
                }
            }
            Event::Escape(_) => self.modes.observe(event, &self.head),
            Event::Osc(terminator) => {
                let Some((code, payload)) = self.head.data().and_then(osc) else {
                    return;
                };
                if detached && payload == b"?" {
                    let reply = match code {
                        10 => b"\x1b]10;rgb:ffff/ffff/ffff".as_slice(),
                        11 => b"\x1b]11;rgb:0000/0000/0000",
                        7501 => b"\x1b]7501;?",
                        _ => return,
                    };
                    replies.extend_from_slice(reply);
                    replies.push(if terminator == b'\\' { 0x1b } else { 0x07 });
                    if terminator == b'\\' {
                        replies.push(b'\\');
                    }
                } else if matches!(code, 0 | 2 | 7 | 133 | 7501 | 7577) && payload != b"?" {
                    self.metadata.observe(code, payload);
                }
            }
        }
    }

    fn csi_reply(&self, final_byte: u8, params: &[u8], replies: &mut Vec<u8>) {
        match (final_byte, params) {
            (b'n', b"5") => replies.extend_from_slice(b"\x1b[0n"),
            (b'n', b"6") => {
                let row = self.lines.saturating_add(1).min(self.rows).max(1);
                let _ = write!(replies, "\x1b[{row};1R");
            }
            (b'c', b"" | b"0") => replies.extend_from_slice(b"\x1b[?62;22c"),
            (b'c', b">" | b">0") => replies.extend_from_slice(b"\x1b[>1;10;0c"),
            (b'u', b"?") => {
                let _ = write!(replies, "\x1b[?{}u", self.modes.kitty_flags());
            }
            (b'p', _) => {
                if let Some(mode) = params.strip_prefix(b"?").and_then(|p| p.strip_suffix(b"$")) {
                    if let Some(mode) = number(mode) {
                        let value = self
                            .modes
                            .dec(mode)
                            .map_or(0, |set| if set { 1 } else { 2 });
                        let _ = write!(replies, "\x1b[?{mode};{value}$y");
                    }
                }
            }
            _ => {}
        }
    }

    pub fn snapshot(&self, state: &[u8]) -> Vec<u8> {
        self.replay(state, RING_CAPACITY, true)
    }

    pub fn exit_snapshot(&self, state: &[u8]) -> Vec<u8> {
        self.replay(state, EXIT_SNAPSHOT_BYTES, false)
    }

    fn replay(&self, state: &[u8], limit: usize, live: bool) -> Vec<u8> {
        let mut bytes = repaint::preamble(self.rows, self.received_output);
        let complete = self.ring.len().saturating_sub(self.head.len);
        let mut tail = self.tail.clone();
        let mut start = 0;
        if !live {
            // Leave space for the preamble, tracked modes and authoritative OSC
            // state within the same 256 KiB bound as the display tail.
            let reserve = bytes.len().saturating_add(state.len()).saturating_add(512);
            let cutoff = complete.saturating_sub(limit.saturating_sub(reserve));
            for &byte in self.ring.iter().take(complete) {
                if start >= cutoff && tail.scanner.len == 0 {
                    break;
                }
                tail.advance(byte);
                start += 1;
            }
        }
        if tail.origin == Start::Tracked && tail.scanner.len == 0 {
            tail.modes.encode(&mut bytes);
        }
        repaint::history(&self.ring, start, complete, &mut bytes);
        if state.len() <= limit.saturating_sub(bytes.len()) || live {
            bytes.extend_from_slice(state);
        }
        if live {
            bytes.extend(self.ring.iter().skip(complete));
        }
        bytes
    }
}

impl Metadata {
    fn observe(&mut self, code: u16, payload: &[u8]) {
        let string = || {
            std::str::from_utf8(payload)
                .ok()
                .filter(|s| !s.is_empty() && !s.chars().any(char::is_control))
                .map(str::to_owned)
        };
        match code {
            0 | 2 => self.title = string(),
            7 => self.cwd = string(),
            133 if matches!(payload.split(|&b| b == b';').next(), Some(b"A" | b"P")) => {
                self.status.clear_live();
            }
            7501 => {
                if let Some(report) = status::decode(payload) {
                    self.status.apply(report);
                }
            }
            7577 => self.resume = string(),
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn terminal_queries_are_detached_only_and_follow_split_sequences() {
        let cases: &[(&[u8], &[u8])] = &[
            (b"\x1b[6n", b"\x1b[4;1R"),
            (b"\x1b[5n", b"\x1b[0n"),
            (b"\x1b[c", b"\x1b[?62;22c"),
            (b"\x1b[>c", b"\x1b[>1;10;0c"),
            (b"\x1b[?u", b"\x1b[?5u"),
            (b"\x1b[?2004$p", b"\x1b[?2004;1$y"),
            (b"\x1b]10;?\x07", b"\x1b]10;rgb:ffff/ffff/ffff\x07"),
            (b"\x1b]11;?\x1b\\", b"\x1b]11;rgb:0000/0000/0000\x1b\\"),
            (b"\x1b]7501;?\x07", b"\x1b]7501;?\x07"),
            (b"\x1b]7501;?\x1b\\", b"\x1b]7501;?\x1b\\"),
        ];
        for &(query, expected) in cases {
            for index in 1..query.len() {
                let mut terminal = Terminal::new(24);
                terminal.write(b"first\nsecond\nthird\n\x1b[>5u\x1b[?2004h", true);
                assert!(terminal.write(&query[..index], true).is_empty());
                assert!(!terminal.at_ground());
                assert_eq!(terminal.write(&query[index..], true), expected);
                assert!(terminal.at_ground());
                assert!(terminal.write(query, false).is_empty());
            }
        }

        let mut terminal = Terminal::new(3);
        assert_eq!(terminal.write(b"\x1b[6n", true), b"\x1b[1;1R");
        assert_eq!(terminal.write(b"\n\n\n\n\n\n\x1b[6n", true), b"\x1b[3;1R");
        assert_eq!(terminal.write(b"\x1b[2J\x1b[6n", true), b"\x1b[1;1R");
    }

    #[test]
    fn terminal_replay_keeps_display_and_state_without_repeating_effects() {
        let discard: &[&[u8]] = &[
            b"\x07",
            b"\x05",
            b"\x1bZ",
            b"\x1b[6n",
            b"\x1b[5n",
            b"\x1b[c",
            b"\x1b[>c",
            b"\x1b[=c",
            b"\x1b[?u",
            b"\x1b[?2004$p",
            b"\x1b[>q",
            b"\x1b[14t",
            b"\x1b[16t",
            b"\x1b[18t",
            b"\x1b[19t",
            b"\x1b[21t",
            b"\x1b]10;?\x07",
            b"\x1b]4;2;?\x1b\\",
            b"\x1b]7501;?\x1b\\",
            b"\x1bP$qm\x1b\\",
            b"\x1b_Gi=2,a=q;AAAA\x1b\\",
            b"\x1b]52;c;ZnJvbQ==\x1b\\",
            b"\x1b]9;alert\x1b\\",
            b"\x1b]99;alert\x1b\\",
            b"\x1b]777;notify;title;body\x1b\\",
            b"\x1b]7;file://work/stale\x1b\\",
            b"\x1b]2;stale title\x07",
            b"\x1b]7501;state=working\x1b\\",
            b"\x1b]7577;opaque\x1b\\",
        ];
        for &sequence in discard {
            for split in 0..sequence.len() {
                let mut terminal = Terminal::new(24);
                terminal.write(b"prefix", false);
                terminal.write(&sequence[..split], false);
                terminal.write(&sequence[split..], false);
                terminal.write("雪".as_bytes(), false);
                terminal.write(b"\x1b[?1049;2004h\x1b[>5u", false);
                let state = b"\x1b]0;Current\x1b\\\x1b]7501;state=blocked\x1b\\";
                terminal.observe_aside(state);
                for replay in [terminal.snapshot(state), terminal.exit_snapshot(state)] {
                    assert!(
                        !replay
                            .windows(sequence.len())
                            .any(|bytes| bytes == sequence),
                        "{sequence:?}"
                    );
                    assert!(replay
                        .windows(9)
                        .any(|bytes| bytes == "prefix雪".as_bytes()));
                    let mut viewer = Terminal::new(24);
                    assert!(viewer.write(&replay, true).is_empty());
                    assert_eq!(viewer.title(), terminal.title());
                    assert_eq!(viewer.program_status(), terminal.program_status());
                    assert_eq!(viewer.modes.kitty_flags(), 5);
                    assert!(viewer.modes.alternate_screen());
                    assert_eq!(viewer.modes.dec(2004), Some(true));
                }
            }
        }
    }

    #[test]
    fn terminal_ring_wrap_restores_modes_and_aligns_utf8_and_controls() {
        for tail in [b"\x1b[?1049h".as_slice(), "雪".as_bytes()] {
            let mut terminal = Terminal::new(24);
            terminal.write(b"\x1b[?2004;1000;1006h\x1b[>1u", false);
            terminal.write(&vec![b'.'; RING_CAPACITY + 1], false);
            terminal.write(tail, false);
            // Evict past the first byte of the latest sequence.
            terminal.write(&vec![b'x'; RING_CAPACITY - tail.len() + 1], false);
            assert_eq!(terminal.start(), Start::Tracked);
            assert_eq!(terminal.ring.front(), Some(&b'x'));
            assert!(terminal.ring.capacity() <= RING_CAPACITY);
            for snapshot in [terminal.snapshot(&[]), terminal.exit_snapshot(&[])] {
                let mut viewer = Terminal::new(24);
                assert!(viewer.write(&snapshot, true).is_empty());
                assert_eq!(viewer.modes.dec(2004), Some(true));
                assert_eq!(viewer.modes.dec(1000), Some(true));
                assert_eq!(viewer.modes.dec(1006), Some(true));
                assert_eq!(
                    viewer.modes.alternate_screen(),
                    terminal.modes.alternate_screen()
                );
            }
            assert!(terminal.exit_snapshot(&[]).len() <= EXIT_SNAPSHOT_BYTES);
            terminal.restart_at_gap();
            assert_eq!(terminal.start(), Start::Unknown);
            terminal.write(&vec![b'x'; RING_CAPACITY + 1], false);
            assert_eq!(terminal.start(), Start::Unknown);
        }
    }

    #[test]
    fn terminal_oversized_strings_do_not_wedge_replay_or_pollute_history() {
        let mut terminal = Terminal::new(24);
        terminal.write(b"\x1b]52;c;", false);
        terminal.write(&vec![b'x'; RING_CAPACITY + 100], false);
        assert!(!terminal.at_ground());
        assert!(terminal.ring.is_empty());
        assert!(!terminal.snapshot(&[]).contains(&b'x'));
        terminal.write(
            b"\x1b\\visible \x1b]7577;opaque\x07\x1b]7;file://work/cwd\x07",
            false,
        );
        assert!(terminal.at_ground());
        assert_eq!(terminal.osc7577(), Some("opaque"));
        assert_eq!(terminal.cwd(), Some("file://work/cwd"));
        assert!(terminal
            .snapshot(&[])
            .windows(7)
            .any(|part| part == b"visible"));
        terminal.write(b"\x1bc", false);
        assert_eq!(terminal.osc7577(), None);
        assert_eq!(terminal.cwd(), None);
    }
}
