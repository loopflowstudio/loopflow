//! Ephemeral Desktop presentation, outside the provider's terminal stream.
//! Desktop creates a private directory per surface and removes it on closure.
use std::io::{self, Read, Write};
use std::os::fd::{AsRawFd, FromRawFd};
use std::os::unix::net::UnixStream;
use std::path::PathBuf;
use std::process::Stdio;
use std::sync::{mpsc, Arc};
use std::time::{Duration, Instant};

use anyhow::Result;
use loopflow_model::id::TerminalId;
use serde::{Deserialize, Serialize};

use super::wire::CloseReason;

const MAX_ATTEMPTS: u32 = 8;

/// A new ticket can only attach the original owner. None confirms its exit.
type Attach = Arc<dyn Fn() -> Result<Option<UnixStream>> + Send + Sync>;

#[derive(Clone)]
pub(super) enum Connector {
    Local(TerminalId),
    Remote(Attach),
    Shell(Attach),
}

impl Connector {
    fn attach(&self) -> Result<Option<UnixStream>> {
        match self {
            Self::Local(terminal) => super::registry::connect_if_hosted(terminal),
            Self::Remote(attach) | Self::Shell(attach) => attach(),
        }
    }

    pub fn shell(&self) -> bool {
        matches!(self, Self::Shell(_))
    }
}

#[derive(Debug)]
pub struct Status {
    path: PathBuf,
    attempts: u32,
    connected_once: bool,
    reading: Reading,
    stream: Option<UnixStream>,
    received: Vec<u8>,
    action: Option<Action>,
    gap: crate::store::RecordingGap,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum State {
    Connecting,
    Connected,
    Reconnecting,
    Unavailable,
    Ended,
}

#[derive(Debug, Serialize, Deserialize)]
struct Reading {
    generation: u64,
    state: State,
    native_ready: bool,
    #[serde(deserialize_with = "Option::deserialize")]
    message: Option<String>,
    #[serde(deserialize_with = "Option::deserialize")]
    close: Option<CloseReason>,
    #[serde(deserialize_with = "Option::deserialize")]
    take_over_cost: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
enum Action {
    Retry,
    TakeOver,
}

impl Status {
    pub fn from_env() -> Option<Self> {
        std::env::var_os("LF_SERVER_STATUS").map(|path| Self::new(path.into()))
    }

    fn new(path: PathBuf) -> Self {
        Self {
            path,
            attempts: 0,
            connected_once: false,
            reading: Reading {
                generation: 0,
                state: State::Connecting,
                native_ready: false,
                message: None,
                close: None,
                take_over_cost: None,
            },
            stream: None,
            received: Vec::new(),
            action: None,
            gap: crate::store::RecordingGap::default(),
        }
    }

    fn publish(&mut self, state: State, close: Option<CloseReason>, message: Option<&str>) {
        self.reading.state = state;
        self.reading.close = close;
        self.reading.message = message.map(str::to_owned);
        if self.stream.is_none() {
            self.refresh(); // A new connection receives the latest reading below.
        } else if let Err(error) = self.write_reading() {
            self.disconnect(&error);
        }
    }

    fn write_reading(&mut self) -> io::Result<()> {
        let mut bytes = serde_json::to_vec(&self.reading)?;
        bytes.push(b'\n');
        if let Some(stream) = &mut self.stream {
            stream.write_all(&bytes)?;
        }
        Ok(())
    }

    fn disconnect(&mut self, error: &io::Error) {
        // A broken/slow status consumer cannot block the provider's byte path.
        // Closing also makes Desktop pause input until the next reading.
        self.stream = None;
        self.received.clear();
        self.action = None;
        if !self.closed() {
            self.gap.note("publish terminal connection status", error);
        }
    }

    fn open_stream(&self) -> io::Result<UnixStream> {
        // A suspended Desktop may not accept. Even connect must not block the relay.
        // SAFETY: socket creates an unowned descriptor, checked before adoption.
        let fd = unsafe { libc::socket(libc::AF_UNIX, libc::SOCK_STREAM, 0) };
        if fd < 0 {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: fd is a new socket owned only by this stream.
        let stream = unsafe { UnixStream::from_raw_fd(fd) };
        stream.set_nonblocking(true)?;
        // SAFETY: fcntl operates on the live owned descriptor.
        if unsafe { libc::fcntl(fd, libc::F_SETFD, libc::FD_CLOEXEC) } < 0 {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: zero is a valid empty sockaddr_un, populated before connect.
        let mut address: libc::sockaddr_un = unsafe { std::mem::zeroed() };
        address.sun_family = libc::AF_UNIX as _;
        let path = self.path.as_os_str().as_encoded_bytes();
        if path.len() >= address.sun_path.len() {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        for (to, from) in address.sun_path.iter_mut().zip(path) {
            *to = *from as _;
        }
        // SAFETY: address points to an initialized Unix address of the given size.
        if unsafe {
            libc::connect(
                stream.as_raw_fd(),
                (&raw const address).cast(),
                std::mem::size_of_val(&address) as _,
            )
        } < 0
        {
            return Err(io::Error::last_os_error());
        }
        Ok(stream)
    }

    fn refresh(&mut self) {
        if self.closed() {
            return;
        }
        if self.stream.is_none() {
            let result = self.open_stream();
            match result {
                Ok(stream) => {
                    self.stream = Some(stream);
                    if let Err(error) = self.write_reading() {
                        self.disconnect(&error);
                        return;
                    }
                    self.gap.recovered();
                }
                Err(error) => {
                    self.disconnect(&error);
                    return;
                }
            }
        }
        let mut bytes = [0; 1024];
        loop {
            match self
                .stream
                .as_mut()
                .expect("status stream connected")
                .read(&mut bytes)
            {
                Ok(0) => {
                    self.disconnect(&io::Error::from(io::ErrorKind::UnexpectedEof));
                    return;
                }
                Ok(n) => self.received.extend_from_slice(&bytes[..n]),
                Err(error) if error.kind() == io::ErrorKind::WouldBlock => break,
                Err(error) => {
                    self.disconnect(&error);
                    return;
                }
            }
            if self.received.len() > 8192 {
                self.disconnect(&io::Error::from(io::ErrorKind::InvalidData));
                return;
            }
        }
        while let Some(end) = self.received.iter().position(|byte| *byte == b'\n') {
            let line: Vec<_> = self.received.drain(..=end).collect();
            if self.reading.state == State::Unavailable {
                match (
                    serde_json::from_slice::<Action>(&line),
                    &self.reading.take_over_cost,
                ) {
                    (Ok(Action::Retry), None) => self.action = Some(Action::Retry),
                    (Ok(Action::TakeOver), Some(_)) => self.action = Some(Action::TakeOver),
                    _ => {}
                }
            }
        }
    }

    /// Only the pane that received the refusal may confirm it, once.
    pub(super) fn await_take_over(&mut self, summary: &str, cost: &str) -> bool {
        self.refresh();
        self.reading.take_over_cost = Some(cost.to_owned());
        self.publish(State::Unavailable, None, Some(summary));
        while !self.closed() {
            self.refresh();
            if let Some(Action::TakeOver) = self.action.take() {
                self.reading.take_over_cost = None;
                self.preparing("Preparing conversation");
                return true;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        false
    }

    pub fn preparing(&mut self, message: &str) {
        self.publish(State::Connecting, None, Some(message));
    }

    pub fn connected(&mut self, shell: bool) {
        self.reading.native_ready = shell;
        self.connected_once = true;
        self.attempts = 0;
        self.publish(State::Connected, None, None);
    }

    pub fn native_ready(&mut self) {
        self.reading.native_ready = true;
        self.publish(self.reading.state, None, None);
    }

    pub fn ended(&mut self, close: Option<CloseReason>, message: Option<&str>) {
        self.publish(State::Ended, close, message);
    }

    pub fn closed(&self) -> bool {
        self.path.parent().is_some_and(|path| {
            matches!(std::fs::metadata(path), Err(error) if error.kind() == io::ErrorKind::NotFound)
        })
    }

    /// Returns the bridge and whether it is a recovery: connection failure
    /// consumed the first attempt.
    pub(super) fn connect(
        &mut self,
        connector: &Connector,
        initial: bool,
        input: &mut super::RelayInput,
    ) -> Result<Option<(UnixStream, bool)>> {
        self.reading.generation += 1;
        self.reading.native_ready = false;
        let waiting = if self.connected_once {
            State::Reconnecting
        } else {
            State::Connecting
        };
        self.publish(waiting, None, None);
        super::relay::discard_reconnect_input(input)?;
        let mut recovered = !initial;
        // Readiness belongs to this first call, never to a Retry cycle. A failed
        // setup consumes it too; installation must repair availability separately.
        let setup_error = if initial {
            match self.prepare(input) {
                Ok(false) => return Ok(None),
                Ok(true) => None,
                Err(error) => {
                    recovered = true;
                    self.attempts = MAX_ATTEMPTS;
                    Some(error.to_string())
                }
            }
        } else {
            None
        };
        // Each cycle is bounded; a native Retry action starts another cycle.
        loop {
            self.publish(waiting, None, setup_error.as_deref());
            super::relay::discard_reconnect_input(input)?;
            let mut reason = "The held terminal did not acknowledge its connection".to_owned();
            while self.attempts < MAX_ATTEMPTS {
                let attempt = self.attempts;
                self.attempts += 1;
                let delay = if initial && attempt == 0 {
                    Duration::ZERO
                } else {
                    Duration::from_millis(100 << attempt.min(5))
                };
                let until = Instant::now() + delay;
                while Instant::now() < until {
                    if !self.wait(input, Duration::from_millis(50))? {
                        return Ok(None);
                    }
                }
                let route = connector.clone();
                let (send, receive) = mpsc::sync_channel(1);
                std::thread::spawn(move || {
                    let _ = send.send(route.attach());
                });
                let result = loop {
                    if !self.wait(input, Duration::from_millis(50))? {
                        return Ok(None);
                    }
                    match receive.try_recv() {
                        Ok(result) => break result,
                        Err(mpsc::TryRecvError::Empty) => continue,
                        Err(mpsc::TryRecvError::Disconnected) => {
                            break Err(anyhow::anyhow!("Connection worker stopped"));
                        }
                    }
                };
                match result {
                    Ok(Some(socket)) => return Ok(Some((socket, recovered))),
                    Ok(None) => {
                        let message = if connector.shell() {
                            "Shell ended"
                        } else if self.connected_once {
                            "Session terminal ended while disconnected; reattach to continue."
                        } else {
                            "Session terminal ended; reattach to continue."
                        };
                        self.ended(None, Some(message));
                        return Ok(None);
                    }
                    Err(error) => {
                        recovered = true;
                        reason = error.to_string();
                    }
                }
            }
            let setup = setup_error
                .as_ref()
                .map(|error| format!("Initial setup failed: {error}. "))
                .unwrap_or_default();
            let message = if connector.shell() {
                format!("Shell unavailable. Last screen is stale. {reason}. Retry only reconnects.")
            } else {
                format!("Session unavailable. Last screen is stale. {setup}{reason}. Check the selected Loopflow installation and Background Items, then Retry. Retry only reconnects. No provider was restarted.")
            };
            self.publish(State::Unavailable, None, Some(&message));
            loop {
                if !self.wait(input, Duration::from_millis(100))? {
                    return Ok(None);
                }
                if let Some(Action::Retry) = self.action.take() {
                    self.attempts = 0;
                    break;
                }
            }
        }
    }

    // Hold the setup child here, so closing a pane cannot leave an installer
    // waiting on the registration lock after its viewer has gone away.
    fn prepare(&mut self, input: &mut super::RelayInput) -> Result<bool> {
        let diagnostic = self.path.with_extension("setup");
        let mut child = crate::installation::server::readiness_command()?
            .stdout(Stdio::null())
            .stderr(std::fs::File::create(&diagnostic)?)
            .spawn()?;
        let deadline = Instant::now() + Duration::from_secs(30);
        let result = (|| -> Result<bool> {
            loop {
                if !self.wait(input, Duration::from_millis(50))? {
                    return Ok(false);
                }
                if let Some(status) = child.try_wait()? {
                    anyhow::ensure!(
                        status.success(),
                        "{}",
                        std::fs::read_to_string(&diagnostic)?
                    );
                    return Ok(true);
                }
                anyhow::ensure!(Instant::now() < deadline, "Loopflow server setup timed out; check the selected installation and Background Items");
            }
        })();
        // Also reap a failed/timed-out setup; no subprocess outlives this call.
        let _ = child.kill();
        let _ = child.wait();
        let _ = std::fs::remove_file(diagnostic);
        result
    }

    // Raw keys are discarded, never treated as Retry or queued across a
    // connection boundary. Closure cancels even a blocked handshake.
    fn wait(&mut self, input: &mut super::RelayInput, delay: Duration) -> io::Result<bool> {
        if self.closed() {
            return Ok(false);
        }
        self.refresh();
        let mut fd = libc::pollfd {
            fd: 0,
            events: libc::POLLIN,
            revents: 0,
        };
        // SAFETY: poll borrows one valid descriptor entry.
        let ready = unsafe { libc::poll(&mut fd, 1, delay.as_millis() as i32) };
        if ready <= 0 {
            return Ok(true);
        }
        let mut bytes = [0; 8192];
        let n = io::stdin().read(&mut bytes)?;
        input.discard(&bytes[..n]);
        Ok(n != 0 && !bytes[..n].contains(&0x1d))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn desktop_status_requires_nullable_fields() {
        let fixture: serde_json::Value = serde_json::from_str(include_str!(
            "../../../../tests/fixtures/dto/server_connection_reading_ended_replaced.json"
        ))
        .unwrap();
        let reading: Reading = serde_json::from_value(fixture.clone()).unwrap();
        assert_eq!(reading.state, State::Ended);
        assert_eq!(reading.close, Some(CloseReason::Replaced));
        assert_eq!(serde_json::to_value(reading).unwrap(), fixture);

        for key in ["message", "close", "take_over_cost"] {
            let mut missing = fixture.clone();
            missing.as_object_mut().unwrap().remove(key);
            assert!(serde_json::from_value::<Reading>(missing).is_err());
        }
    }

    #[test]
    fn only_the_offered_action_can_resume_a_pane() {
        let fixture: serde_json::Value = serde_json::from_str(include_str!(
            "../../../../tests/fixtures/dto/server_connection_reading_take_over.json"
        ))
        .unwrap();
        let directory = tempfile::tempdir().unwrap();
        let mut status = Status::new(directory.path().join("status.sock"));
        let (stream, mut pane) = UnixStream::pair().unwrap();
        stream.set_nonblocking(true).unwrap();
        status.stream = Some(stream);
        status.reading = serde_json::from_value(fixture.clone()).unwrap();
        assert_eq!(serde_json::to_value(&status.reading).unwrap(), fixture);
        pane.write_all(b"{\"kind\":\"retry\"}\n").unwrap();
        status.refresh();
        assert!(status.action.is_none());
        status.reading.take_over_cost = None;
        pane.write_all(b"{\"kind\":\"take_over\"}\n").unwrap();
        status.refresh();
        assert!(status.action.is_none());
        pane.write_all(b"{\"kind\":\"retry\"}\n").unwrap();
        status.refresh();
        assert!(matches!(status.action.take(), Some(Action::Retry)));
    }

    #[test]
    fn closing_a_waiting_pane_cancels_take_over() {
        let directory = tempfile::tempdir().unwrap();
        let mut status = Status::new(directory.path().join("status.sock"));
        directory.close().unwrap();
        assert!(!status.await_take_over("Running elsewhere", "Cost"));
    }
}
