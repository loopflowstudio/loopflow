//! VT sequence boundaries shared by live observation, eviction, and replay.

#[derive(Debug, Clone, Copy, Default)]
enum State {
    #[default]
    Ground,
    Escape,
    EscapeIntermediate,
    Csi,
    Osc,
    OscEscape,
    String,
    StringEscape,
}

#[derive(Debug, Clone, Copy)]
pub(crate) enum Event {
    Pending,
    Text,
    Escape(u8),
    Csi(u8),
    Osc(u8),
    Discard,
}

#[derive(Debug, Clone)]
pub(crate) struct Scanner<const CAPACITY: usize> {
    state: State,
    utf8: u8,
    pub len: usize,
    pub finished: usize,
    buffer: [u8; CAPACITY],
    used: usize,
}

impl<const CAPACITY: usize> Default for Scanner<CAPACITY> {
    fn default() -> Self {
        Self {
            state: State::Ground,
            utf8: 0,
            len: 0,
            finished: 0,
            buffer: [0; CAPACITY],
            used: 0,
        }
    }
}

impl<const CAPACITY: usize> Scanner<CAPACITY> {
    pub fn data(&self) -> Option<&[u8]> {
        self.buffer.get(..self.used)
    }

    fn push(&mut self, byte: u8, limit: usize) {
        if self.used < CAPACITY.min(limit) {
            self.buffer[self.used] = byte;
            self.used += 1;
        } else {
            self.used = CAPACITY + 1;
        }
    }

    fn finish(&mut self, event: Event) -> Event {
        self.state = State::Ground;
        self.finished = self.len;
        self.len = 0;
        event
    }

    fn escape(&mut self, byte: u8) -> Event {
        self.used = 0;
        self.state = match byte {
            b'[' => State::Csi,
            b']' => State::Osc,
            b'P' | b'_' | b'^' | b'X' => State::String,
            0x20..=0x2f => State::EscapeIntermediate,
            0x30..=0x7e => return self.finish(Event::Escape(byte)),
            _ => return self.finish(Event::Discard),
        };
        Event::Pending
    }

    pub fn scan(&mut self, byte: u8) -> Event {
        if self.utf8 != 0 {
            if byte & 0xc0 == 0x80 {
                self.utf8 -= 1;
                self.len += 1;
                return if self.utf8 == 0 {
                    self.finish(Event::Text)
                } else {
                    Event::Pending
                };
            }
            self.utf8 = 0;
            self.len = 0;
        }

        self.len += 1;
        match self.state {
            State::Ground => {
                self.utf8 = match byte {
                    0xc2..=0xdf => 1,
                    0xe0..=0xef => 2,
                    0xf0..=0xf4 => 3,
                    _ => 0,
                };
                match byte {
                    0x1b => self.state = State::Escape,
                    // Standalone C1 bytes are not UTF-8 and may be interpreted as
                    // controls by viewers. Keep them out of replay.
                    0x80..=0x9f => return self.finish(Event::Discard),
                    _ if self.utf8 == 0 => return self.finish(Event::Text),
                    _ => {}
                }
            }
            _ if matches!(byte, 0x18 | 0x1a) => return self.finish(Event::Discard),
            State::OscEscape | State::StringEscape if byte == b'\\' => {
                return self.finish(match self.state {
                    State::OscEscape => Event::Osc(byte),
                    _ => Event::Discard,
                });
            }
            _ if byte == 0x1b => {
                self.state = match self.state {
                    State::Osc => State::OscEscape,
                    State::String => State::StringEscape,
                    _ => {
                        self.len = 1;
                        State::Escape
                    }
                };
            }
            State::Escape => return self.escape(byte),
            State::OscEscape | State::StringEscape => {
                // An ESC with a different final aborts the string and starts
                // a new sequence at that ESC.
                self.len = 2;
                return self.escape(byte);
            }
            State::EscapeIntermediate => match byte {
                0x30..=0x7e => return self.finish(Event::Escape(byte)),
                0x20..=0x2f => {}
                _ => return self.finish(Event::Discard),
            },
            State::Csi => match byte {
                0x40..=0x7e => return self.finish(Event::Csi(byte)),
                0x20..=0x3f => self.push(byte, 64),
                // Display replay drops CSI with embedded controls, even if the
                // real terminal executes the C0 while parsing the CSI.
                _ => self.used = CAPACITY + 1,
            },
            State::Osc if byte == 0x07 => return self.finish(Event::Osc(byte)),
            State::Osc => self.push(byte, CAPACITY),
            State::String => {}
        }
        Event::Pending
    }
}

pub(crate) fn osc(data: &[u8]) -> Option<(u16, &[u8])> {
    let separator = data.iter().position(|&b| b == b';').unwrap_or(data.len());
    let code = number(&data[..separator])?;
    let payload = data.get(separator + 1..).unwrap_or_default();
    Some((code, payload))
}

pub(crate) fn number(bytes: &[u8]) -> Option<u16> {
    std::str::from_utf8(bytes).ok()?.parse().ok()
}
