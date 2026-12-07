//! Question-free display replay and cleanup of modes set in the viewer.

use std::collections::VecDeque;

use crate::scanner::{number, osc, Event, Scanner};

/// Restore default input modes, plain style and the viewer's configured colors.
pub const RESET_MODES: &[u8] = b"\x1b[<65535u\x1b[=0u\x1b[>4;0m\x1b[?1l\x1b>\x1b[?9l\x1b[?1000l\x1b[?1001l\x1b[?1002l\x1b[?1003l\x1b[?1004l\x1b[?1005l\x1b[?1006l\x1b[?1015l\x1b[?1016l\x1b[?2004l\x1b[?25h\x1b[0m\x1b]104\x1b\\\x1b]110\x1b\\\x1b]111\x1b\\\x1b]112\x1b\\";
/// Reset drawing state while preserving cursor position.
pub const RESET_DRAWING: &[u8] =
    b"\x1b[s\x1b[?6l\x1b[?7h\x1b[r\x1b[u\x1b(B\x1b)B\x0f\x1b]8;;\x1b\\";

pub(crate) fn preamble(rows: u16, received_output: bool) -> Vec<u8> {
    let mut bytes = b"\x1b[0m\x1b[?25h".to_vec();
    if received_output {
        bytes.extend_from_slice(b"\x1b[?1047l\x1b[?47l");
        bytes.extend_from_slice(RESET_MODES);
        bytes.extend_from_slice(RESET_DRAWING);
        for _ in 0..rows {
            bytes.extend_from_slice(b"\r\n");
        }
        bytes.extend_from_slice(b"\x1b[H\x1b[J");
    }
    bytes
}

pub(crate) fn history(ring: &VecDeque<u8>, start: usize, end: usize, out: &mut Vec<u8>) {
    let mut scanner = Scanner::<4096>::default();
    let mut retained = start..start;
    for (index, &byte) in ring.iter().enumerate().take(end).skip(start) {
        let keep = match scanner.scan(byte) {
            Event::Pending | Event::Discard => false,
            Event::Text => !matches!(byte, 0x05 | 0x07),
            Event::Escape(final_byte) => final_byte != b'Z',
            Event::Csi(final_byte) => scanner.data().is_some_and(|data| match final_byte {
                b'n' | b'c' | b't' | b'x' => false,
                b'u' | b'q' if data.starts_with(b"?") || data.starts_with(b">") => {
                    final_byte == b'u' && data.starts_with(b">")
                }
                b'p' => data == b"!",
                b'J' => number(data) != Some(3),
                _ => true,
            }),
            Event::Osc(_) => scanner.data().and_then(osc).is_some_and(|(code, payload)| {
                matches!(code, 4 | 8 | 10..=12 | 104 | 110..=112 | 133)
                    && !payload.split(|&b| b == b';').any(|field| field == b"?")
                    && std::str::from_utf8(payload).is_ok_and(|s| !s.chars().any(char::is_control))
            }),
        };
        if keep {
            let first = index + 1 - scanner.finished;
            if retained.end != first {
                out.extend(ring.range(retained));
                retained = first..first;
            }
            retained.end = index + 1;
        }
    }
    out.extend(ring.range(retained));
}

/// Whether output left a viewer on the alternate screen. Only exit that
/// screen when it is active, since 1049-reset restores a saved cursor.
#[derive(Debug, Default)]
pub struct AlternateScreen {
    pub entered: bool,
    scanner: Scanner<64>,
}

impl AlternateScreen {
    pub fn observe(&mut self, bytes: &[u8]) {
        for &byte in bytes {
            match self.scanner.scan(byte) {
                Event::Escape(b'c') if self.scanner.finished == 2 => self.entered = false,
                Event::Csi(final_byte @ (b'h' | b'l')) => {
                    if let Some(params) =
                        self.scanner.data().and_then(|data| data.strip_prefix(b"?"))
                    {
                        if params
                            .split(|&b| b == b';')
                            .filter_map(number)
                            .any(|mode| matches!(mode, 47 | 1047 | 1049))
                        {
                            self.entered = final_byte == b'h';
                        }
                    }
                }
                _ => {}
            }
        }
    }
}
