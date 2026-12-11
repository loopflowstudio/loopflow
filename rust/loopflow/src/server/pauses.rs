//! Deterministic pauses for server subscription tests.
use std::time::Duration;

type Pauses = std::collections::HashMap<(String, &'static str), Pause>;
static PAUSES: std::sync::LazyLock<std::sync::Mutex<Pauses>> =
    std::sync::LazyLock::new(Default::default);
pub(super) struct Pause {
    queued: Option<tokio::sync::oneshot::Sender<()>>,
    entered: Option<tokio::sync::oneshot::Sender<()>>,
    release: std::sync::mpsc::Receiver<()>,
    finished: Option<tokio::sync::oneshot::Sender<()>>,
}
impl Pause {
    pub(super) fn wait(&mut self) {
        let _ = self.entered.take().unwrap().send(());
        self.release.recv_timeout(Duration::from_secs(30)).unwrap();
    }
}
impl Drop for Pause {
    fn drop(&mut self) {
        if let Some(finished) = self.finished.take() {
            let _ = finished.send(());
        }
    }
}
pub(super) fn take_pause(id: &str, stage: &'static str) -> Option<Pause> {
    let mut pause = PAUSES.lock().unwrap().remove(&(id.to_owned(), stage))?;
    let _ = pause.queued.take().unwrap().send(());
    Some(pause)
}
pub(super) struct Paused {
    pub queued: tokio::sync::oneshot::Receiver<()>,
    pub entered: tokio::sync::oneshot::Receiver<()>,
    pub release: std::sync::mpsc::Sender<()>,
    pub finished: tokio::sync::oneshot::Receiver<()>,
}
pub(super) fn pause(id: &str, stage: &'static str) -> Paused {
    let (queued, queue) = tokio::sync::oneshot::channel();
    let (entered, enter) = tokio::sync::oneshot::channel();
    let (release, wait) = std::sync::mpsc::channel();
    let (finished, finish) = tokio::sync::oneshot::channel();
    assert!(PAUSES
        .lock()
        .unwrap()
        .insert(
            (id.into(), stage),
            Pause {
                queued: Some(queued),
                entered: Some(entered),
                release: wait,
                finished: Some(finished),
            }
        )
        .is_none());
    Paused {
        queued: queue,
        entered: enter,
        release,
        finished: finish,
    }
}
