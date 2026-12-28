//! Retain PTY output and publish Session metadata to viewers.

use std::path::{Path, PathBuf};

use loopflow_model::program_status::{Report, State};
use loopflow_terminal::Terminal;

use super::LIMIT;

pub(super) struct Output {
    pub(super) terminal: Terminal,
    pending_reports: Vec<u8>,
    directory: Option<PathBuf>,
    /// A changed directory viewers have not been told to enter.
    changed_directory: Option<PathBuf>,
    title: Option<String>,
}

impl Output {
    pub fn new() -> Self {
        Self {
            terminal: Terminal::new(24),
            pending_reports: Vec::new(),
            directory: None,
            changed_directory: None,
            title: None,
        }
    }

    pub fn snapshot(&self) -> Vec<u8> {
        self.terminal.snapshot(&self.state())
    }

    /// The current directory, title and Program Status for an attaching viewer.
    pub fn state(&self) -> Vec<u8> {
        let mut bytes = Vec::new();
        if let Some(report) = self.directory.as_deref().and_then(local_directory_report) {
            bytes.extend(report.as_bytes());
        } else if let Some(uri) = self.terminal.cwd() {
            // Shells report OSC 7 at prompts. Replay the latest URI without
            // asking the viewer's process to enter that directory.
            bytes.extend_from_slice(b"\x1b]7;");
            bytes.extend_from_slice(uri.as_bytes());
            bytes.extend_from_slice(b"\x1b\\");
        }
        // The launcher can publish its title before the Session lookup finishes.
        if let Some(title) = self.title.as_deref().or_else(|| self.terminal.title()) {
            bytes.extend(title_report(title));
        }
        bytes.extend(self.terminal.program_status().replay());
        bytes
    }

    pub fn report(&mut self, id: String, state: State, progress: Option<u8>) {
        if !id.starts_with("lf/")
            || id.len() > 128
            || !id
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"/_.-".contains(&b))
        {
            return;
        }
        let bytes = Report {
            state,
            id: Some(id),
            progress: progress.filter(|p| *p <= 100 && state == State::Working),
            kind: None,
            app: None,
            title: None,
            msg: None,
        }
        .encode();
        if self.pending_reports.len() + bytes.len() <= LIMIT {
            self.pending_reports.extend(bytes);
        }
    }

    /// Publish the connected provider's cwd through the same serialized stream
    /// as status reports, including when a viewer attaches after the launch.
    pub fn directory(&mut self, cwd: &Path) {
        let Some(report) = local_directory_report(cwd) else {
            return;
        };
        if self.directory.as_deref() != Some(cwd) {
            self.pending_reports.extend(report.as_bytes());
            self.directory = Some(cwd.to_path_buf());
            self.changed_directory = Some(cwd.to_path_buf());
        }
    }

    pub fn title(&mut self, title: &str) {
        self.title = Some(title.chars().filter(|ch| !ch.is_control()).collect());
    }

    /// The published directory, for a viewer that just attached.
    pub fn current_directory(&self) -> Option<&Path> {
        self.directory.as_deref()
    }

    /// The directory attached viewers have yet to enter.
    pub fn take_changed_directory(&mut self) -> Option<PathBuf> {
        self.changed_directory.take()
    }

    pub fn take_reports(&mut self) -> Option<Vec<u8>> {
        if !self.terminal.at_ground() {
            return None;
        }
        // The Session owns its title even when a provider publishes an older
        // launch-time name. Compare parsed state, without another OSC parser.
        let title = self
            .title
            .as_deref()
            .filter(|title| self.terminal.title().unwrap_or_default() != *title);
        if self.pending_reports.is_empty() && title.is_none() {
            return None;
        }
        let mut reports = std::mem::take(&mut self.pending_reports);
        if let Some(title) = title {
            reports.extend(title_report(title));
        }
        // Reduce lf reports at the same stream boundary where viewers receive
        // them, through the same parser as native provider reports.
        self.terminal.observe_aside(&reports);
        Some(reports)
    }
}

fn title_report(title: &str) -> Vec<u8> {
    format!("\x1b]0;{title}\x07").into_bytes()
}

/// A directory report naming this Machine, which owns `cwd`.
pub fn local_directory_report(cwd: &Path) -> Option<String> {
    directory_report(cwd, &gethostname::gethostname().to_string_lossy())
}

fn directory_report(cwd: &Path, host: &str) -> Option<String> {
    let mut uri = reqwest::Url::from_directory_path(cwd).ok()?;
    // The execution host owns this path. A remote viewer must never mistake it
    // for a directory on the viewer's Machine.
    uri.set_host(Some(host)).ok()?;
    // Terminals can compare OSC 7 hosts case-sensitively. Validate the authority
    // with Url, but retain the OS spelling instead of its lowercase DNS form.
    let normalized_host = uri.host_str()?;
    let host = if normalized_host.eq_ignore_ascii_case(host) {
        host
    } else {
        normalized_host
    };
    Some(format!("\x1b]7;file://{host}{}\x1b\\", uri.path()))
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::{directory_report, local_directory_report, Output};
    use loopflow_model::program_status::{Kind, Records, Report, State};
    use loopflow_terminal::Terminal;

    #[test]
    fn attachment_replays_launch_title_before_session_name_lookup() {
        let mut output = Output::new();
        output.terminal.write(b"\x1b]0;checkout\x07", false);
        let mut viewer = Terminal::new(24);
        viewer.write(&output.snapshot(), false);
        assert_eq!(viewer.title(), Some("checkout"));

        output.title("checkout");
        assert!(output.take_reports().is_none());
        output.title("Resume repair");
        viewer.write(&output.take_reports().unwrap(), false);
        assert_eq!(viewer.title(), Some("Resume repair"));
    }

    #[test]
    fn session_renames_wait_for_complete_sequences_and_replay_on_attach() {
        for sequence in [
            b"\x1b]0;provider title\x07".as_slice(),
            b"\x1b]0;provider title\x1b\\",
            b"\x1b[38;2;12;34;56m",
            b"\x1bP$qm\x1b\\",
            "雪".as_bytes(),
        ] {
            for split in 1..sequence.len() {
                let mut output = Output::new();
                output.title("checkout");
                assert_eq!(output.take_reports().unwrap(), b"\x1b]0;checkout\x07");
                output.terminal.write(&sequence[..split], false);
                output.title("intermediate name");
                output.title("Resume repair\x07\x1b");
                assert!(output.take_reports().is_none(), "{sequence:?} at {split}");
                let snapshot = output.snapshot();
                let title = b"\x1b]0;Resume repair\x07";
                assert!(snapshot.windows(title.len()).any(|bytes| bytes == title));
                let mut viewer = Terminal::new(24);
                viewer.write(&snapshot, false);
                output.terminal.write(&sequence[split..], false);
                viewer.write(&sequence[split..], false);
                let report = output.take_reports().unwrap();
                assert_eq!(report, title);
                viewer.write(&report, false);
                assert!(viewer.at_ground());
                assert_eq!(viewer.title(), Some("Resume repair"));
                output.title("Resume repair");
                assert!(output.take_reports().is_none());
                // A later Claude title or terminal reset cannot leave the
                // launch-time name over the Session's current name.
                for provider in [b"\x1b]2;old name\x07".as_slice(), b"\x1bc"] {
                    output.terminal.write(provider, false);
                    assert_eq!(output.take_reports().unwrap(), title);
                    assert_eq!(output.terminal.title(), Some("Resume repair"));
                }
            }
        }
    }

    #[test]
    fn directory_report_identifies_execution_host_and_escapes_paths() {
        assert_eq!(
            directory_report(Path::new("/work/research notes/雪"), "remote.example").unwrap(),
            "\x1b]7;file://remote.example/work/research%20notes/%E9%9B%AA/\x1b\\"
        );
        assert!(directory_report(Path::new("relative"), "remote.example").is_none());
        assert_eq!(
            directory_report(
                Path::new("/work/research notes"),
                "Jacks-MacBook-Pro-2.local"
            )
            .unwrap(),
            "\x1b]7;file://Jacks-MacBook-Pro-2.local/work/research%20notes/\x1b\\"
        );
        assert!(directory_report(Path::new("/work"), "host\x1b\\").is_none());
    }

    #[test]
    fn attachment_replays_only_the_current_shell_directory_until_reset() {
        let mut output = Output::new();
        output.terminal.write(b"\x1b]7;file://host/work\x07", false);
        output
            .terminal
            .write(b"\x1b]7;kitty-shell-cwd://host/work/My App\x07$ ", false);
        let mut viewer = Terminal::new(24);
        viewer.write(&output.snapshot(), false);
        assert_eq!(viewer.cwd(), Some("kitty-shell-cwd://host/work/My App"));
        assert_eq!(output.current_directory(), None);
        assert_eq!(output.take_changed_directory(), None);

        output.terminal.write(b"\x1bc", false);
        viewer.write(&output.snapshot(), false);
        assert_eq!(viewer.cwd(), None);
    }

    #[test]
    fn directory_reports_survive_attachment_without_splitting_provider_sequences() {
        let mut output = Output::new();
        output.terminal.write(b"\x1b]0;unfinished", false);
        output.directory(Path::new("/work/research notes/雪"));
        assert!(output.take_reports().is_none());
        let snapshot = output.snapshot();
        let expected = local_directory_report(Path::new("/work/research notes/雪"))
            .unwrap()
            .into_bytes();
        assert!(snapshot
            .windows(expected.len())
            .any(|part| part == expected));
        assert!(snapshot.ends_with(b"\x1b]0;unfinished"));
        output.terminal.write(b" title\x07", false);
        assert_eq!(output.take_reports().unwrap(), expected);
        output.directory(Path::new("/work/delivery"));
        let moved = local_directory_report(Path::new("/work/delivery"))
            .unwrap()
            .into_bytes();
        assert_eq!(output.take_reports().unwrap(), moved);
        output.terminal.write(b"\x1b]7;file://other/tmp\x07", false);
        let snapshot = output.snapshot();
        assert!(snapshot.windows(moved.len()).any(|part| part == moved));
        assert!(!String::from_utf8_lossy(&snapshot).contains("file://other/tmp"));
        assert!(!snapshot
            .windows(expected.len())
            .any(|part| part == expected));
        output.directory(Path::new("/work/delivery"));
        assert!(output.take_reports().is_none());
    }

    fn restored(output: &Output) -> Records {
        let mut viewer = Terminal::new(24);
        viewer.write(b"\x1b]7501;id=old:state=working\x1b\\", false);
        viewer.write(&output.snapshot(), false);
        viewer.program_status().clone()
    }

    #[test]
    fn program_status_survives_detached_updates_and_clear() {
        let mut output = Output::new();
        for detached in [false, true] {
            for (state, expected) in [
                ("working", Some(State::Working)),
                ("idle", Some(State::Idle)),
                ("blocked", Some(State::Blocked)),
                ("done", Some(State::Done)),
                ("clear", None),
            ] {
                let report = format!("\x1b]7501;state={state}\x1b\\");
                for byte in report.bytes() {
                    output.terminal.write(&[byte], detached);
                }
                let status = restored(&output);
                assert_eq!(status, *output.terminal.program_status());
                assert_eq!(status.records.len(), usize::from(expected.is_some()));
                assert_eq!(status.records.first().map(|report| report.state), expected);
            }
        }
    }

    #[test]
    fn program_status_replay_keeps_metadata_and_replaces_missing_fields() {
        let mut output = Output::new();
        let report = Report {
            state: State::Blocked,
            id: Some("worker/job".into()),
            kind: Some(Kind::Permission),
            progress: Some(73),
            app: Some("claude-code".into()),
            title: Some("Révision".into()),
            msg: Some("Apply **literal** changes?".into()),
        };
        // Independent provider bytes exercise both callback decoding and replay encoding.
        output.terminal.write(b"\x1b]7501;id=worker/job:state=blocked:kind=permission:progress=73:app=claude-code:title=UsOpdmlzaW9u:msg=QXBwbHkgKipsaXRlcmFsKiogY2hhbmdlcz8=\x1b\\",
            true,
        );
        assert_eq!(restored(&output).records, vec![report]);
        output
            .terminal
            .write(b"\x1b]7501;id=worker/job:state=working\x07", true);
        let current = restored(&output);
        assert_eq!(current.records[0].state, State::Working);
        assert_eq!(current.records[0].msg, None);
        assert_eq!(current.records[0].kind, None);
        assert_eq!(current.records[0].progress, None);
        output
            .terminal
            .write(b"\x1b]7501;state=idle:msg=AA==\x07", true);
        assert_eq!(
            restored(&output),
            current,
            "invalid reports cannot replace evidence"
        );
    }

    #[test]
    fn program_status_clear_prompt_and_reset_apply_to_provider_and_lf_records() {
        let mut output = Output::new();
        for (id, state) in [
            ("lf/job", "working"),
            ("lf/job/step", "blocked"),
            ("lf/jobs", "done"),
            ("other", "error"),
        ] {
            output.terminal.write(
                format!("\x1b]7501;id={id}:state={state}\x07").as_bytes(),
                true,
            );
        }
        output.report("lf/job".into(), State::Clear, None);
        output.take_reports().unwrap();
        let records = restored(&output).records;
        assert_eq!(
            records
                .iter()
                .map(|r| r.id.as_deref().unwrap())
                .collect::<Vec<_>>(),
            ["lf/jobs", "other"]
        );

        output.report("lf/active".into(), State::Working, Some(10));
        output.take_reports().unwrap();
        output
            .terminal
            .write(b"\x1b]7501;state=blocked\x07\x1b]133;A\x07", true);
        assert_eq!(
            restored(&output).records,
            records,
            "prompt retires live claims only"
        );
        output.terminal.write(b"\x1bc", true);
        assert!(restored(&output).records.is_empty());
    }

    #[test]
    fn program_status_replay_preserves_update_order_and_evicts_oldest() {
        let mut output = Output::new();
        for id in (0..64).chain([0, 64]) {
            output.terminal.write(
                format!("\x1b]7501;id=r{id}:state=working\x07").as_bytes(),
                true,
            );
        }
        let records = restored(&output).records;
        assert_eq!(records.len(), 64);
        assert_eq!(records[0].id.as_deref(), Some("r2"));
        assert_eq!(records[62].id.as_deref(), Some("r0"));
        assert_eq!(records[63].id.as_deref(), Some("r64"));
    }

    #[test]
    fn program_status_lf_reports_wait_for_the_provider_sequence_to_finish() {
        let mut output = Output::new();
        output.terminal.write(b"\x1b]7501;state=blocked", true);
        output.report("lf/job".into(), State::Working, None);
        assert!(output.take_reports().is_none());
        let mut viewer = Terminal::new(24);
        viewer.write(&output.snapshot(), false);
        output.terminal.write(b"\x07", true);
        viewer.write(b"\x07", false);
        viewer.write(&output.take_reports().unwrap(), false);
        assert_eq!(viewer.program_status(), output.terminal.program_status());
        assert_eq!(restored(&output).records.len(), 2);
    }
}
