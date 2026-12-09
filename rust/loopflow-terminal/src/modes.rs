use std::io::Write;

use crate::scanner::{number, Event, Scanner};

const DEC_MODES: [u16; 15] = [
    1, 6, 7, 25, 1000, 1002, 1003, 1004, 1005, 1006, 1015, 1016, 2004, 9, 1001,
];
const DEFAULT_DEC: u16 = (1 << 2) | (1 << 3);
const MOUSE_TRACKING: u16 = (1 << 4) | (1 << 5) | (1 << 6) | (1 << 13) | (1 << 14);
const MOUSE_ENCODING: u16 = (1 << 8) | (1 << 9) | (1 << 10) | (1 << 11);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
struct Keyboard {
    flags: [u16; 9],
    depth: usize,
}

impl Keyboard {
    fn apply(&mut self, prefix: u8, params: &[u8]) {
        let mut params = params.split(|&byte| byte == b';');
        let first = params.next().and_then(number);
        match prefix {
            b'>' if self.depth < self.flags.len() - 1 => {
                self.depth += 1;
                self.flags[self.depth] = first.unwrap_or(0) & 31;
            }
            b'<' => {
                self.depth = self.depth.saturating_sub(usize::from(first.unwrap_or(1)));
            }
            b'=' => {
                let flags = first.unwrap_or(0) & 31;
                let active = &mut self.flags[self.depth];
                match params.next().and_then(number).unwrap_or(1) {
                    1 => *active = flags,
                    2 => *active |= flags,
                    3 => *active &= !flags,
                    _ => {}
                }
            }
            _ => {}
        }
    }

    fn encode(self, bytes: &mut Vec<u8>) {
        let _ = write!(bytes, "\x1b[={}u", self.flags[0]);
        for flags in &self.flags[1..self.depth + 1] {
            let _ = write!(bytes, "\x1b[>{flags}u");
        }
    }
}

/// Input and screen modes that can survive eviction of their setting bytes.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Modes {
    dec: u16,
    alternate: Option<u16>,
    keypad: bool,
    modify_other_keys: u16,
    primary_keys: Keyboard,
    alternate_keys: Keyboard,
}

impl Default for Modes {
    fn default() -> Self {
        Self {
            dec: DEFAULT_DEC,
            alternate: None,
            keypad: false,
            modify_other_keys: 0,
            primary_keys: Keyboard::default(),
            alternate_keys: Keyboard::default(),
        }
    }
}

impl Modes {
    pub fn alternate_screen(&self) -> bool {
        self.alternate.is_some()
    }

    pub fn dec(&self, mode: u16) -> Option<bool> {
        match mode {
            47 | 1047 | 1049 => Some(self.alternate.is_some()),
            _ => dec_bit(mode).map(|bit| self.dec & bit != 0),
        }
    }

    pub fn kitty_flags(&self) -> u16 {
        let keyboard = if self.alternate_screen() {
            &self.alternate_keys
        } else {
            &self.primary_keys
        };
        keyboard.flags[keyboard.depth]
    }

    fn set_dec(&mut self, mode: u16, enabled: bool) {
        if matches!(mode, 47 | 1047 | 1049) {
            if enabled && self.alternate.is_none() {
                self.alternate = Some(mode);
            } else if !enabled {
                self.alternate = None;
            }
        } else if let Some(bit) = dec_bit(mode) {
            if enabled {
                let exclusive = [MOUSE_TRACKING, MOUSE_ENCODING]
                    .into_iter()
                    .find(|group| group & bit != 0)
                    .unwrap_or(0);
                self.dec = (self.dec & !exclusive) | bit;
            } else {
                self.dec &= !bit;
            }
        }
    }

    pub(crate) fn observe<const N: usize>(&mut self, event: Event, scanner: &Scanner<N>) {
        if let Event::Escape(final_byte) = event {
            if scanner.finished == 2 {
                match final_byte {
                    b'=' => self.keypad = true,
                    b'>' => self.keypad = false,
                    b'c' => *self = Self::default(),
                    _ => {}
                }
            }
        } else if let (Event::Csi(final_byte), Some(data)) = (event, scanner.data()) {
            match (final_byte, data.split_first()) {
                (b'h' | b'l', Some((&b'?', params))) => {
                    for mode in params.split(|&b| b == b';').filter_map(number) {
                        self.set_dec(mode, final_byte == b'h');
                    }
                }
                (b'u', Some((&prefix, params))) => {
                    if self.alternate_screen() {
                        self.alternate_keys.apply(prefix, params);
                    } else {
                        self.primary_keys.apply(prefix, params);
                    }
                }
                (b'm', _) if data == b">4" => self.modify_other_keys = 0,
                (b'm', _) if data.starts_with(b">4;") => {
                    if let Some(level @ 0..=2) = number(&data[3..]) {
                        self.modify_other_keys = level;
                    }
                }
                _ => {}
            }
        }
    }

    pub(crate) fn encode(&self, bytes: &mut Vec<u8>) {
        self.primary_keys.encode(bytes);
        // Restore even an inactive alternate screen's keyboard stack: the
        // retained bytes may subsequently switch into it.
        if let Some(mode) = self.alternate {
            let _ = write!(bytes, "\x1b[?{mode}h");
            self.alternate_keys.encode(bytes);
        } else if self.alternate_keys != Keyboard::default() {
            bytes.extend_from_slice(b"\x1b[?47h");
            self.alternate_keys.encode(bytes);
            bytes.extend_from_slice(b"\x1b[?47l");
        }
        for (index, mode) in DEC_MODES.into_iter().enumerate() {
            let bit = 1 << index;
            if (DEFAULT_DEC ^ self.dec) & bit != 0 {
                let operation = if self.dec & bit != 0 { 'h' } else { 'l' };
                let _ = write!(bytes, "\x1b[?{mode}{operation}");
            }
        }
        if self.keypad {
            bytes.extend_from_slice(b"\x1b=");
        }
        if self.modify_other_keys != 0 {
            let _ = write!(bytes, "\x1b[>4;{}m", self.modify_other_keys);
        }
    }
}

fn dec_bit(mode: u16) -> Option<u16> {
    DEC_MODES
        .iter()
        .position(|&m| m == mode)
        .map(|index| 1 << index)
}
