//! Shared filesystem watch for provider transcript homes, routed through
//! [`crate::observe::Cache`]'s single process-wide watcher. Events are hints:
//! they make the observation cache read a changed transcript's turn again, and
//! its reconcile interval catches what they miss. Every subscription reading
//! that transcript shares the one reading.
//!
//! OpenCode writes every conversation into one SQLite store, and FSEvents
//! reports no write to it while OpenCode holds it open. OpenCode snapshots
//! the worktree under the same home as each step starts and finishes, so any
//! event under its home hints each OpenCode conversation read; one read costs
//! a query on that store, a few milliseconds.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use crate::observe::{Cache, TranscriptWatchGuard};

/// Watch each harness's shared home through `cache`'s single shared filesystem
/// watcher until the returned guard drops. Missing homes and failed watches
/// use the reconcile interval. Install errors are logged.
pub fn watch(cache: &Arc<Cache>) -> TranscriptWatchGuard {
    cache.watch_transcripts()
}

/// Coalesce a batch before resolving paths or touching the observation cache.
#[derive(Default)]
pub(crate) struct TranscriptHints {
    paths: HashSet<PathBuf>,
    creates: HashSet<PathBuf>,
    created_transcript: bool,
}

impl TranscriptHints {
    pub(crate) fn record(&mut self, path: &Path, store: Option<&Path>, created: bool) {
        if let Some(store) = store {
            self.paths.insert(store.to_owned());
            return;
        }
        if created {
            self.creates.insert(path.to_owned());
        }
        if path.extension().is_some_and(|ext| ext == "jsonl") {
            self.paths.insert(path.to_owned());
            self.created_transcript |= created;
        }
    }

    pub(crate) fn deliver(mut self, cache: &Cache) {
        for path in self.creates {
            loopflow_harness::transcript::invalidate_misses(Some(&path));
        }
        if !self.paths.is_empty() {
            // Facts can use either spelling of a path reported by the watcher.
            let resolved: Vec<_> = self
                .paths
                .iter()
                .filter_map(|path| path.canonicalize().ok().filter(|resolved| resolved != path))
                .collect();
            self.paths.extend(resolved);
            cache.hint_transcripts(Some(&self.paths), self.created_transcript);
        }
    }
}

#[cfg(test)]
mod tests {
    use std::io::Write;
    use std::path::Path;
    use std::sync::Arc;
    use std::time::SystemTime;

    use super::{Cache, TranscriptHints};
    use loopflow_harness::transcript::live::TurnState;
    use loopflow_harness::HarnessKind;

    const RUNNING: &str = r#"{"type":"user","userType":"external","timestamp":"2026-11-10T16:25:37Z","message":{"content":"Explain the build"}}"#;
    const ENDED: &str = r#"{"type":"assistant","timestamp":"2026-11-10T16:27:51Z","message":{"id":"m","model":"claude-opus-5-5","stop_reason":"end_turn","usage":{"input_tokens":5,"output_tokens":7}}}"#;

    #[test]
    fn a_grown_transcript_gives_every_subscriber_the_same_one_reading() {
        let home = tempfile::tempdir().unwrap();
        let path = home.path().join("projects/-work/c.jsonl");
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, format!("{RUNNING}\n")).unwrap();
        let cache = Arc::new(Cache::default());
        let source = loopflow_harness::transcript::Source::File(path.clone());
        let read = || crate::observe::transcript_turn(HarnessKind::Claude, &source);

        let subscribers = (0..8).map(|_| cache.capture(read)).collect::<Vec<_>>();
        assert!(subscribers
            .iter()
            .all(|(turn, _)| turn.as_ref().unwrap().state == TurnState::Running));

        std::fs::OpenOptions::new()
            .append(true)
            .open(&path)
            .unwrap()
            .write_all(format!("{ENDED}\n").as_bytes())
            .unwrap();
        cache.refresh_due_at(SystemTime::now());
        assert!(
            subscribers.iter().all(|(_, seen)| !seen.changed()),
            "the reconcile interval has not passed and no event arrived"
        );

        let mut hints = TranscriptHints::default();
        hints.record(&path, None, false);
        hints.deliver(&cache);
        // The hint makes it due after TURN_HINTED, not immediately.
        cache.refresh_due_at(SystemTime::now());
        assert!(subscribers.iter().all(|(_, seen)| !seen.changed()));

        cache.refresh_due_at(
            SystemTime::now() + crate::observe::TURN_HINTED + std::time::Duration::from_millis(10),
        );
        assert!(subscribers.iter().all(|(_, seen)| seen.changed()));
        let (after, _) = cache.capture(read);
        let after = after.unwrap();
        assert_eq!(after.state, TurnState::Ended);
        assert_eq!(after.usage.unwrap().output_tokens, 7);
    }

    #[test]
    fn only_transcript_files_are_hinted() {
        let mut hints = TranscriptHints::default();
        let transcript = Path::new("/nowhere/a.jsonl");
        for path in [
            transcript,
            Path::new("/nowhere/a"),
            Path::new("/nowhere/settings.json"),
        ] {
            hints.record(path, None, false);
        }
        assert_eq!(hints.paths, [transcript.to_owned()].into());
    }

    #[test]
    fn a_snapshot_under_opencodes_home_hints_its_store() {
        let store = Path::new("/nowhere/opencode/opencode.db");
        let snapshot = Path::new("/nowhere/opencode/snapshot/e2c4/b0db/index");
        let mut hints = TranscriptHints::default();
        hints.record(snapshot, Some(store), true);
        assert_eq!(hints.paths, [store.to_owned()].into());
        assert!(hints.creates.is_empty());
        assert!(!hints.created_transcript);
    }
}
