//! A native client's exit text names its own resume commands, which bypass lf
//! and, for a remote Codex client, a server that no longer exists. While a client
//! runs, the held terminal withholds what it prints after restoring the terminal and
//! shows lf's return line instead. A client that ends without restoring its
//! terminal (Codex on SIGTERM) gets it restored here, before that line.

use std::time::{Duration, Instant};

use super::terminal::{ViewerModes, RESET_MODES};
use super::LIMIT;

/// Output after a client restores its terminal is exit text only if the client
/// exits within this window; otherwise it was ordinary output.
const EXIT_WINDOW: Duration = Duration::from_secs(5);

pub(crate) fn return_lines(session: &str, title: &str) -> (String, String) {
    let name = if title.is_empty() {
        "the conversation".to_owned()
    } else {
        format!("“{}”", title)
    };
    let command = format!("lf resume {session}");
    (
        format!("Left {name}. Continue with: {command}"),
        format!("Detached from {name}; it keeps running. Return with: {command}"),
    )
}

#[derive(Debug)]
pub(super) struct NativeClient {
    exit: String,
    pub detach: String,
    /// The client has put its terminal in raw mode at some point.
    was_raw: bool,
    held: Vec<u8>,
    since: Option<Instant>,
    modes: ViewerModes,
}

impl NativeClient {
    pub fn new(exit: String, detach: String) -> Self {
        Self {
            exit,
            detach,
            was_raw: false,
            held: Vec::new(),
            since: None,
            modes: ViewerModes::default(),
        }
    }

    pub fn rename(&mut self, session: &str, title: &str) -> bool {
        let (exit, detach) = return_lines(session, title);
        self.exit = exit;
        let changed = self.detach != detach;
        self.detach = detach;
        changed
    }

    /// Bytes to deliver now from output read while the client's terminal was
    /// `raw` or not.
    pub fn accept(&mut self, raw: bool, bytes: &[u8]) -> Vec<u8> {
        self.modes.observe(bytes);
        if raw {
            self.was_raw = true;
            self.since = None;
            let mut ready = std::mem::take(&mut self.held);
            ready.extend_from_slice(bytes);
            return ready;
        }
        if !self.was_raw {
            return bytes.to_vec();
        }
        self.held.extend_from_slice(bytes);
        self.since.get_or_insert_with(Instant::now);
        if self.held.len() > LIMIT / 16 {
            self.since = None;
            return std::mem::take(&mut self.held);
        }
        Vec::new()
    }

    /// When held output stops being a possible exit message.
    pub fn expires_at(&self) -> Option<Instant> {
        self.since.map(|since| since + EXIT_WINDOW)
    }

    /// Held output that outlived the exit window.
    pub fn expire(&mut self) -> Vec<u8> {
        if self.expires_at().is_some_and(|at| at <= Instant::now()) {
            self.since = None;
            return std::mem::take(&mut self.held);
        }
        Vec::new()
    }

    /// Output withheld from a client whose end was never reported.
    pub fn release(self) -> Vec<u8> {
        self.held
    }

    /// The client exited: keep its terminal restoration, replace its text.
    /// The replaced text goes to the held terminal's log, so a provider's last error
    /// is never lost. A client that died leaving its terminal `raw` has it
    /// put back by `restore` first.
    pub fn finish(self, raw: bool, restore: impl FnOnce()) -> Vec<u8> {
        if self.held.iter().any(|byte| !byte.is_ascii_whitespace()) {
            eprintln!(
                "native client exit output (replaced on screen):\n{}",
                String::from_utf8_lossy(&self.held)
            );
        }
        let mut bytes = Vec::new();
        if self.was_raw && raw {
            restore();
            if self.modes.alternate_screen {
                bytes.extend_from_slice(b"\x1b[?1049l");
            }
            bytes.extend_from_slice(RESET_MODES);
        }
        bytes.extend(controls(&self.held));
        bytes.extend_from_slice(format!("\r\n{}\r\n", self.exit).as_bytes());
        bytes
    }
}

/// Mode and cursor sequences restore the viewer's terminal. String sequences
/// (titles, queries, graphics) and text are the client's exit message.
fn controls(bytes: &[u8]) -> Vec<u8> {
    let mut kept = Vec::new();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] != 0x1b {
            i += 1;
            continue;
        }
        let start = i;
        i += 1;
        match bytes.get(i) {
            Some(b'[') => {
                i += 1;
                while i < bytes.len() && !(0x40..=0x7e).contains(&bytes[i]) {
                    i += 1;
                }
                i = (i + 1).min(bytes.len());
                kept.extend_from_slice(&bytes[start..i]);
            }
            Some(b']' | b'P' | b'_' | b'^' | b'X') => {
                while i < bytes.len() {
                    if bytes[i] == 0x07 {
                        i += 1;
                        break;
                    }
                    if bytes[i] == 0x1b && bytes.get(i + 1) == Some(&b'\\') {
                        i += 2;
                        break;
                    }
                    i += 1;
                }
            }
            Some(b'(' | b')') => {
                i = (i + 2).min(bytes.len());
                kept.extend_from_slice(&bytes[start..i]);
            }
            Some(_) => {
                i += 1;
                kept.extend_from_slice(&bytes[start..i]);
            }
            None => {}
        }
    }
    kept
}

#[cfg(test)]
mod tests {
    use std::os::fd::AsRawFd;

    use super::{controls, NativeClient};

    fn is_raw(fd: i32) -> bool {
        // SAFETY: tcgetattr writes into a live termios; the descriptor is borrowed.
        unsafe {
            let mut termios = std::mem::zeroed::<libc::termios>();
            libc::tcgetattr(fd, &mut termios) == 0 && termios.c_lflag & libc::ICANON == 0
        }
    }

    fn restore(fd: i32, cooked: libc::termios) -> impl FnOnce() {
        move || {
            // SAFETY: restores attributes read from this terminal.
            unsafe {
                libc::tcsetattr(fd, libc::TCSANOW, &cooked);
            }
        }
    }

    fn terminal() -> (std::fs::File, std::fs::File) {
        let (mut master, mut slave) = (-1, -1);
        // SAFETY: openpty initializes both descriptors on success.
        let rc = unsafe {
            libc::openpty(
                &mut master,
                &mut slave,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                std::ptr::null_mut(),
            )
        };
        assert_eq!(rc, 0);
        // SAFETY: openpty returned two newly owned descriptors.
        unsafe {
            use std::os::fd::FromRawFd;
            (
                std::fs::File::from_raw_fd(master),
                std::fs::File::from_raw_fd(slave),
            )
        }
    }

    fn set_raw(fd: i32, raw: bool) {
        // SAFETY: termios is read from a live descriptor before modification.
        unsafe {
            let mut termios = std::mem::zeroed::<libc::termios>();
            libc::tcgetattr(fd, &mut termios);
            if raw {
                libc::cfmakeraw(&mut termios);
            } else {
                termios.c_lflag |= libc::ICANON | libc::ECHO;
            }
            libc::tcsetattr(fd, libc::TCSANOW, &termios);
        }
    }

    #[test]
    fn rename_updates_both_return_lines_even_when_the_short_title_is_unchanged() {
        let mut client = NativeClient::new("old".into(), "old".into());
        assert!(client.rename("session", "one two three four"));
        assert!(!client.rename("session", "one two three four"));
        assert!(client.rename("session", "one two three five"));
        assert_eq!(
            client.detach,
            "Detached from “one two three five”; it keeps running. Return with: lf resume session"
        );
        assert_eq!(
            client.finish(false, || panic!()),
            "\r\nLeft “one two three five”. Continue with: lf resume session\r\n".as_bytes()
        );
    }

    #[test]
    fn exit_text_after_terminal_restoration_becomes_the_lf_line() {
        let (master, slave) = terminal();
        let mut client = NativeClient::new("Left it.".into(), "Detached.".into());
        assert_eq!(
            client.accept(is_raw(master.as_raw_fd()), b"Starting\r\n"),
            b"Starting\r\n"
        );
        set_raw(slave.as_raw_fd(), true);
        assert_eq!(
            client.accept(is_raw(master.as_raw_fd()), b"frame"),
            b"frame"
        );
        set_raw(slave.as_raw_fd(), false);
        let exit = b"\x1b[?1049l\x1b[?25h\x1b]0;title\x07To continue, run:\r\n  codex resume 1\r\n";
        assert!(client.accept(is_raw(master.as_raw_fd()), exit).is_empty());
        assert_eq!(
            client.finish(is_raw(master.as_raw_fd()), || panic!("was not raw")),
            b"\x1b[?1049l\x1b[?25h\r\nLeft it.\r\n"
        );
    }

    fn cooked(fd: i32) -> libc::termios {
        // SAFETY: tcgetattr writes into a live termios.
        unsafe {
            let mut termios = std::mem::zeroed::<libc::termios>();
            assert_eq!(libc::tcgetattr(fd, &mut termios), 0);
            termios
        }
    }

    #[test]
    fn a_client_that_dies_raw_on_the_alternate_screen_is_restored_before_the_lf_line() {
        let (master, slave) = terminal();
        set_raw(slave.as_raw_fd(), false);
        let before = cooked(master.as_raw_fd());
        let mut client = NativeClient::new("Left it.".into(), "Detached.".into());
        set_raw(slave.as_raw_fd(), true);
        client.accept(
            is_raw(master.as_raw_fd()),
            b"\x1b[?1049h\x1b[?1000h\x1b[>5uframe",
        );
        assert_eq!(
            client.finish(
                is_raw(master.as_raw_fd()),
                restore(master.as_raw_fd(), before)
            ),
            [
                b"\x1b[?1049l".as_slice(),
                super::RESET_MODES,
                b"\r\nLeft it.\r\n"
            ]
            .concat()
        );
        assert!(!is_raw(slave.as_raw_fd()));
    }

    #[test]
    fn an_inline_client_that_dies_raw_keeps_its_screen() {
        let (master, slave) = terminal();
        set_raw(slave.as_raw_fd(), false);
        let before = cooked(master.as_raw_fd());
        let mut client = NativeClient::new("Left it.".into(), "Detached.".into());
        set_raw(slave.as_raw_fd(), true);
        client.accept(is_raw(master.as_raw_fd()), b"\x1b[?2004hframe");
        assert_eq!(
            client.finish(
                is_raw(master.as_raw_fd()),
                restore(master.as_raw_fd(), before)
            ),
            [super::RESET_MODES, b"\r\nLeft it.\r\n"].concat()
        );
    }

    #[test]
    fn output_after_a_client_returns_to_its_terminal_is_delivered() {
        let (master, slave) = terminal();
        let mut client = NativeClient::new("Left it.".into(), "Detached.".into());
        set_raw(slave.as_raw_fd(), true);
        client.accept(is_raw(master.as_raw_fd()), b"frame");
        set_raw(slave.as_raw_fd(), false);
        assert!(client
            .accept(is_raw(master.as_raw_fd()), b"shell output\r\n")
            .is_empty());
        set_raw(slave.as_raw_fd(), true);
        assert_eq!(
            client.accept(is_raw(master.as_raw_fd()), b"next frame"),
            b"shell output\r\nnext frame"
        );
    }

    #[test]
    fn controls_keep_terminal_modes_and_drop_text_and_strings() {
        assert_eq!(
            controls(b"\x1b[0mhi\x1bP+q\x1b\\\x1b_Ga=q\x1b\\\x1b(B\x1b7done\x1b[?2004l"),
            b"\x1b[0m\x1b(B\x1b7\x1b[?2004l"
        );
    }
}
