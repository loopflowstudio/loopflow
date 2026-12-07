use std::sync::Arc;
use std::time::{Duration, Instant};

use loopflow_model::id::TerminalId;
use tokio::sync::watch;

use super::output::Output;

const COALESCE_WINDOW: Duration = Duration::from_millis(60);

/// A retained screen at a complete VT boundary. The terminal ID distinguishes
/// a replacement even when a slow receiver misses the intervening empty frame.
#[derive(PartialEq, Eq)]
pub struct ObservedScreen {
    pub terminal: TerminalId,
    pub size: (u16, u16),
    /// Viewer-driven grid changes since this terminal was taken up.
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

/// The relay gives this observer read-only access to output. It has no holder
/// connection and takes no part in managing viewers.
pub(super) struct ScreenObserver {
    sender: ScreenSender,
    dirty: bool,
    last_read: Option<Instant>,
}

impl ScreenObserver {
    pub fn new(sender: ScreenSender) -> Self {
        Self {
            sender,
            dirty: true,
            last_read: None,
        }
    }

    pub fn dirty(&mut self) {
        self.dirty = true;
    }

    pub fn deadline(&self, output: &Output) -> Option<Instant> {
        self.last_read
            .filter(|_| self.dirty && output.ready() && self.sender.receiver_count() != 0)
            .map(|at| at + COALESCE_WINDOW)
    }

    pub fn publish(
        &mut self,
        terminal: &TerminalId,
        size: (u16, u16),
        grid_revision: u64,
        output: &Output,
        now: Instant,
    ) {
        if self.sender.receiver_count() == 0
            || !self.dirty
            || !output.ready()
            || self.last_read.is_some_and(|at| now < at + COALESCE_WINDOW)
        {
            return;
        }
        self.dirty = false;
        self.last_read = Some(now);
        let Some(terminal_screen) = output.terminal() else {
            return;
        };
        let text = match terminal_screen.text() {
            Ok(text) => text,
            Err(error) => {
                tracing::warn!(%error, "could not read the held terminal screen");
                return;
            }
        };
        let screen = ObservedScreen {
            terminal: terminal.clone(),
            size,
            grid_revision,
            rows: text.lines().map(str::to_owned).collect(),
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
        let mut output = Output::new(true).unwrap();
        let (sender, mut receiver) = watch::channel(None);
        let mut observer = ScreenObserver::new(sender);
        let start = Instant::now();
        output.process(1, b"leading", false);
        observer.publish(&terminal, size, grid_revision, &output, start);
        assert_eq!(
            receiver.borrow_and_update().as_ref().unwrap().rows[0],
            "leading"
        );

        output.process(1, b" and trailing\x1b[", false);
        observer.dirty();
        let trailing = start + COALESCE_WINDOW;
        observer.publish(&terminal, size, grid_revision, &output, trailing);
        assert!(!receiver.has_changed().unwrap());
        assert_eq!(observer.deadline(&output), None);

        output.process(1, b"0m", false);
        assert_eq!(observer.deadline(&output), Some(trailing));
        observer.publish(
            &terminal,
            size,
            grid_revision,
            &output,
            trailing - Duration::from_millis(1),
        );
        assert!(!receiver.has_changed().unwrap());
        observer.publish(&terminal, size, grid_revision, &output, trailing);
        assert_eq!(
            receiver.borrow_and_update().as_ref().unwrap().rows[0],
            "leading and trailing"
        );

        observer.dirty();
        observer.publish(
            &terminal,
            size,
            grid_revision,
            &output,
            trailing + COALESCE_WINDOW,
        );
        assert!(!receiver.has_changed().unwrap());
        assert_eq!(observer.deadline(&output), None);

        drop(receiver);
        observer.dirty();
        observer.publish(
            &terminal,
            size,
            grid_revision,
            &output,
            trailing + COALESCE_WINDOW * 2,
        );
        assert_eq!(observer.last_read, Some(trailing + COALESCE_WINDOW));
        assert_eq!(observer.deadline(&output), None);
    }
}
