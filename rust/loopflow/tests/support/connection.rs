//! Desktop's end of the per-pane status socket, across opener and relay.
use std::io::{Read, Write};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::PathBuf;
use std::time::{Duration, Instant};

use serde_json::Value;

pub struct ConnectionStatus {
    pub path: PathBuf,
    listener: UnixListener,
    state: std::cell::RefCell<ConnectionStatusState>,
}

#[derive(Default)]
struct ConnectionStatusState {
    socket: Option<UnixStream>,
    received: Vec<u8>,
    reading: Option<Value>,
}

impl ConnectionStatus {
    pub fn new(path: PathBuf) -> Self {
        let listener = UnixListener::bind(&path).unwrap();
        listener.set_nonblocking(true).unwrap();
        Self {
            path,
            listener,
            state: Default::default(),
        }
    }

    pub fn reading(&self) -> Option<Value> {
        let mut state = self.state.borrow_mut();
        if state.socket.is_none() {
            if let Ok((stream, _)) = self.listener.accept() {
                stream.set_nonblocking(true).unwrap();
                state.socket = Some(stream);
            }
        }
        let mut bytes = [0; 8192];
        while let Some(socket) = &mut state.socket {
            match socket.read(&mut bytes) {
                Ok(0) => {
                    state.socket = None;
                    break;
                }
                Ok(n) => state.received.extend_from_slice(&bytes[..n]),
                Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => break,
                Err(error) => panic!("status: {error}"),
            }
        }
        while let Some(end) = state.received.iter().position(|b| *b == b'\n') {
            let line: Vec<_> = state.received.drain(..=end).collect();
            state.reading = Some(serde_json::from_slice(&line).unwrap());
        }
        state.reading.clone()
    }

    pub fn take_over(&self) {
        self.state
            .borrow_mut()
            .socket
            .as_mut()
            .unwrap()
            .write_all(b"{\"kind\":\"take_over\"}\n")
            .unwrap();
    }

    pub fn wait_for(&self, state: &str, generation: u64) -> Value {
        self.wait_until(state, |reading| {
            reading["state"] == state && reading["generation"].as_u64().unwrap() >= generation
        })
    }

    pub fn wait_until(&self, expected: &str, matches: impl Fn(&Value) -> bool) -> Value {
        let deadline = Instant::now() + Duration::from_secs(30);
        loop {
            match self.reading() {
                Some(reading) if matches(&reading) => return reading,
                reading => assert!(
                    Instant::now() < deadline,
                    "Expected {expected}, got {reading:?}"
                ),
            }
            std::thread::sleep(Duration::from_millis(20));
        }
    }
}
