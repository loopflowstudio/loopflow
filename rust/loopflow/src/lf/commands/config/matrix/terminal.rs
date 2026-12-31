use std::fs::File;
use std::io::{self, IsTerminal, Read, Write};
use std::os::fd::{AsFd, AsRawFd, RawFd};

use loopflow_execution::output::truncate;

fn size() -> (usize, usize) {
    let mut dimensions = std::mem::MaybeUninit::<libc::winsize>::zeroed();
    // SAFETY: TIOCGWINSZ receives an aligned, writable winsize buffer.
    if unsafe {
        libc::ioctl(
            libc::STDOUT_FILENO,
            libc::TIOCGWINSZ,
            dimensions.as_mut_ptr(),
        )
    } == 0
    {
        // SAFETY: A successful TIOCGWINSZ initializes the winsize.
        let dimensions = unsafe { dimensions.assume_init() };
        (dimensions.ws_col.into(), dimensions.ws_row.into())
    } else {
        (0, 0)
    }
}

pub fn available() -> bool {
    io::stdin().is_terminal()
        && io::stdout().is_terminal()
        && !std::env::var("TERM").is_ok_and(|term| term == "dumb")
        && {
            let (width, height) = size();
            width >= 80 && height >= 24
        }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Key {
    Up,
    Down,
    Enter,
    Escape,
    Exit,
    Byte(u8),
}

pub struct Terminal {
    input: File,
    output: io::StdoutLock<'static>,
    original: libc::termios,
}

impl Terminal {
    pub fn enter() -> io::Result<Self> {
        // Read directly from a duplicate so a buffered stdin cannot hide
        // escape sequence bytes from poll.
        let input = File::from(io::stdin().as_fd().try_clone_to_owned()?);
        let fd = input.as_raw_fd();
        let mut original = std::mem::MaybeUninit::<libc::termios>::uninit();
        // SAFETY: input keeps fd open and tcgetattr initializes the buffer on success.
        let original = unsafe {
            check(libc::tcgetattr(fd, original.as_mut_ptr()))?;
            original.assume_init()
        };
        let mut raw = original;
        // SAFETY: raw is initialized and input keeps fd open for tcsetattr.
        unsafe {
            libc::cfmakeraw(&mut raw);
            check(libc::tcsetattr(fd, libc::TCSAFLUSH, &raw))?;
        }
        let mut terminal = Self {
            input,
            output: io::stdout().lock(),
            original,
        };
        terminal.output.write_all(b"\x1b[?1049h\x1b[?25l")?;
        terminal.output.flush()?;
        Ok(terminal)
    }

    pub fn width(&self) -> usize {
        size().0
    }

    pub fn height(&self) -> usize {
        size().1
    }

    pub fn screen(&mut self, lines: &[String]) -> io::Result<()> {
        let (width, height) = size();
        let mut frame = String::from("\x1b[H\x1b[2J");
        for (index, line) in lines.iter().take(height).enumerate() {
            if index > 0 {
                frame.push_str("\r\n");
            }
            frame.push_str(&truncate(line, width.max(1)));
        }
        self.output.write_all(frame.as_bytes())?;
        self.output.flush()
    }

    fn byte(&mut self) -> io::Result<Option<u8>> {
        let mut buffer = [0];
        Ok((self.input.read(&mut buffer)? > 0).then_some(buffer[0]))
    }

    pub fn key(&mut self) -> io::Result<Key> {
        Ok(match self.byte()? {
            None | Some(3 | 4) => Key::Exit,
            Some(b'\r' | b'\n') => Key::Enter,
            Some(27) => {
                let fd = self.input.as_raw_fd();
                if !ready(fd)? {
                    Key::Escape
                } else {
                    match self.byte()? {
                        Some(b'[' | b'O') => {
                            // Consume a whole CSI sequence, including any
                            // modifier bytes. Do not dispatch the tail as keys.
                            let mut last = None;
                            while ready(fd)? {
                                last = self.byte()?;
                                if last.is_none_or(|b| (0x40..=0x7e).contains(&b)) {
                                    break;
                                }
                            }
                            match last {
                                Some(b'A') => Key::Up,
                                Some(b'B') => Key::Down,
                                _ => Key::Byte(0),
                            }
                        }
                        _ => Key::Byte(0),
                    }
                }
            }
            Some(byte) => Key::Byte(byte),
        })
    }

    pub fn prompt(&mut self, title: &str, help: &str) -> io::Result<Option<String>> {
        let mut input = Vec::new();
        loop {
            let typed = String::from_utf8_lossy(&input);
            self.screen(&[
                title.into(),
                help.into(),
                String::new(),
                format!("> {}▏", super::safe(&typed)),
            ])?;
            match self.key()? {
                Key::Enter => return Ok(Some(typed.into_owned())),
                Key::Exit | Key::Escape => return Ok(None),
                Key::Byte(8 | 127) => {
                    while input.pop().is_some_and(|b| (0x80..0xc0).contains(&b)) {}
                }
                Key::Byte(21) => input.clear(),
                Key::Byte(b) if b >= b' ' => input.push(b),
                _ => {}
            }
        }
    }

    pub fn detail(&mut self, title: &str, lines: Vec<String>) -> io::Result<()> {
        let width = self.width().max(1);
        let mut wrapped = Vec::new();
        for line in lines {
            let mut remaining = line.as_str();
            while let Some((end, _)) = remaining.char_indices().nth(width) {
                let split = remaining[..end]
                    .rfind(' ')
                    .filter(|i| *i > 0)
                    .unwrap_or(end);
                wrapped.push(remaining[..split].to_owned());
                remaining = remaining[split..].trim_start();
            }
            wrapped.push(remaining.to_owned());
        }
        let lines = wrapped;
        let mut offset = 0usize;
        loop {
            let visible = self.height().saturating_sub(3).max(1);
            offset = offset.min(lines.len().saturating_sub(visible));
            let mut screen = vec![
                title.into(),
                "↑↓ scroll  Enter / Esc back".into(),
                String::new(),
            ];
            screen.extend(lines.iter().skip(offset).take(visible).cloned());
            self.screen(&screen)?;
            match self.key()? {
                Key::Enter | Key::Escape | Key::Exit | Key::Byte(b'q') => return Ok(()),
                Key::Up | Key::Byte(b'k') => offset = offset.saturating_sub(1),
                Key::Down | Key::Byte(b'j') => offset += 1,
                _ => {}
            }
        }
    }
}

impl Drop for Terminal {
    fn drop(&mut self) {
        let fd = self.input.as_raw_fd();
        // SAFETY: input still owns fd and original was initialized by tcgetattr.
        unsafe { libc::tcsetattr(fd, libc::TCSANOW, &self.original) };
        let _ = self.output.write_all(b"\x1b[?25h\x1b[?1049l");
        let _ = self.output.flush();
    }
}

fn check(result: libc::c_int) -> io::Result<()> {
    if result < 0 {
        Err(io::Error::last_os_error())
    } else {
        Ok(())
    }
}

fn ready(fd: RawFd) -> io::Result<bool> {
    let mut poll = libc::pollfd {
        fd,
        events: libc::POLLIN,
        revents: 0,
    };
    // SAFETY: poll receives one initialized, writable pollfd, matching the count.
    let result = unsafe { libc::poll(&mut poll, 1, 35) };
    if result < 0 && io::Error::last_os_error().kind() == io::ErrorKind::Interrupted {
        return Ok(false);
    }
    check(result)?;
    Ok(result > 0 && poll.revents & libc::POLLIN != 0)
}
