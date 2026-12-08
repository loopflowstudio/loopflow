use std::sync::Arc;
use std::time::{Duration, Instant};

use loopflow_model::id::TerminalId;
use loopflow_terminal::Terminal;
use tokio::sync::watch;

const COALESCE_WINDOW: Duration = Duration::from_millis(60);

/// A retained screen at a complete VT boundary. The terminal ID distinguishes
/// a replacement even when a slow receiver misses the intervening empty frame.
#[derive(PartialEq, Eq)]
pub struct ObservedScreen {
    pub terminal: TerminalId,
    pub size: (u16, u16),
    /// Grid changes and output gaps since this terminal was taken up.
    pub grid_revision: u64,
    pub rows: Vec<String>,
}

impl std::fmt::Debug for ObservedScreen {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("ObservedScreen")
            .field("terminal", &self.terminal)
            .field("size", &self.size)
            .field("grid_revision", &self.grid_revision)
            .field("row_count", &self.rows.len())
            .finish()
    }
}

pub(super) type ScreenSender = watch::Sender<Option<Arc<ObservedScreen>>>;

/// A grid reconstructed from the retained output when a watch starts. Further
/// output updates the grid until the watch ends.
pub(super) struct ScreenObserver {
    sender: ScreenSender,
    parser: vt100::Parser,
    dirty: bool,
    last_read: Option<Instant>,
}

impl ScreenObserver {
    pub fn new(sender: ScreenSender, size: (u16, u16), terminal: &Terminal) -> Self {
        let mut parser = vt100::Parser::new(size.0, size.1, 0);
        parser.process(&terminal.snapshot(&[]));
        Self {
            sender,
            parser,
            dirty: true,
            last_read: None,
        }
    }

    pub fn write(&mut self, bytes: &[u8]) {
        self.parser.process(bytes);
        self.dirty = true;
    }

    pub fn resize(&mut self, rows: u16, cols: u16) {
        self.parser.screen_mut().set_size(rows, cols);
        self.dirty = true;
    }

    pub fn reset(&mut self, size: (u16, u16)) {
        self.parser = vt100::Parser::new(size.0, size.1, 0);
        self.clear();
    }

    pub fn deadline(&self, at_ground: bool) -> Option<Instant> {
        self.last_read
            .filter(|_| self.dirty && at_ground && self.sender.receiver_count() != 0)
            .map(|at| at + COALESCE_WINDOW)
    }

    pub fn publish(
        &mut self,
        terminal: &TerminalId,
        size: (u16, u16),
        grid_revision: u64,
        at_ground: bool,
        now: Instant,
    ) {
        if self.sender.receiver_count() == 0
            || !self.dirty
            || !at_ground
            || self.last_read.is_some_and(|at| now < at + COALESCE_WINDOW)
        {
            return;
        }
        self.dirty = false;
        self.last_read = Some(now);
        let screen = ObservedScreen {
            terminal: terminal.clone(),
            size,
            grid_revision,
            rows: self.parser.screen().rows(0, size.1).collect(),
        };
        self.sender.send_if_modified(|previous| {
            if previous.as_deref() == Some(&screen) {
                return false;
            }
            *previous = Some(Arc::new(screen));
            true
        });
    }

    pub fn clear(&mut self) {
        self.sender
            .send_if_modified(|screen| screen.take().is_some());
        self.dirty = true;
        self.last_read = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn passive_live_tail_reads_on_both_edges_and_only_between_complete_sequences() {
        let terminal = TerminalId::new();
        let size = (24, 80);
        let grid_revision = 0;
        let mut output = Terminal::new(size.0);
        output.write(b"leading", false);
        let (sender, mut receiver) = watch::channel(None);
        let mut observer = ScreenObserver::new(sender, size, &output);
        let start = Instant::now();
        observer.publish(&terminal, size, grid_revision, output.at_ground(), start);
        assert_eq!(
            receiver.borrow_and_update().as_ref().unwrap().rows[0],
            "leading"
        );

        let bytes = b" and trailing\x1b[";
        output.write(bytes, false);
        observer.write(bytes);
        let trailing = start + COALESCE_WINDOW;
        observer.publish(&terminal, size, grid_revision, output.at_ground(), trailing);
        assert!(!receiver.has_changed().unwrap());
        assert_eq!(observer.deadline(output.at_ground()), None);

        output.write(b"0m", false);
        observer.write(b"0m");
        assert_eq!(observer.deadline(output.at_ground()), Some(trailing));
        observer.publish(
            &terminal,
            size,
            grid_revision,
            output.at_ground(),
            trailing - Duration::from_millis(1),
        );
        assert!(!receiver.has_changed().unwrap());
        observer.publish(&terminal, size, grid_revision, output.at_ground(), trailing);
        assert_eq!(
            receiver.borrow_and_update().as_ref().unwrap().rows[0],
            "leading and trailing"
        );

        observer.write(b"\x1b[0m");
        observer.publish(
            &terminal,
            size,
            grid_revision,
            output.at_ground(),
            trailing + COALESCE_WINDOW,
        );
        assert!(!receiver.has_changed().unwrap());
        assert_eq!(observer.deadline(output.at_ground()), None);

        drop(receiver);
        observer.write(b"\x1b[0m");
        observer.publish(
            &terminal,
            size,
            grid_revision,
            output.at_ground(),
            trailing + COALESCE_WINDOW * 2,
        );
        assert_eq!(observer.last_read, Some(trailing + COALESCE_WINDOW));
        assert_eq!(observer.deadline(output.at_ground()), None);
    }
}
