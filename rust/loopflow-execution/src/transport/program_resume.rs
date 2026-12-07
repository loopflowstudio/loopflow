use std::fmt;
use std::fs::File;
use std::io::{self, IsTerminal, Write};
use std::os::fd::AsFd;
use std::time::{SystemTime, UNIX_EPOCH};

use loopflow_model::id::LfSessionId;
use loopflow_model::program_resume::{Action, Report};

use super::STREAM_ENV;

pub const TOKEN_ENV: &str = "OSC7577_TOKEN";
const PORTABLE_SEQUENCE_BYTES: usize = 2048;

/// Reports to the outer terminal. Dropping this value leaves its record intact.
pub struct Emitter {
    token: String,
    stdout: File,
}

impl fmt::Debug for Emitter {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Emitter").finish_non_exhaustive()
    }
}

impl Emitter {
    pub fn for_stdout(json: bool) -> Option<Self> {
        Self::for_output(&io::stdout(), json)
    }

    pub(super) fn for_output(stdout: &(impl IsTerminal + AsFd), json: bool) -> Option<Self> {
        if json
            || !stdout.is_terminal()
            || std::env::var_os(STREAM_ENV).is_some()
            || std::env::var_os("LF_SERVER_STATUS").is_some()
        {
            return None;
        }
        let token = std::env::var(TOKEN_ENV).ok()?;
        if !(22..=64).contains(&token.len())
            || !token
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"_-".contains(&b))
        {
            return None;
        }
        let stdout = File::from(stdout.as_fd().try_clone_to_owned().ok()?);
        Some(Self { token, stdout })
    }

    pub fn report(&self, session: &LfSessionId) {
        self.emit(Self::resume(session));
    }

    pub fn clear(&self) {
        if !crate::agent::interrupted() {
            self.emit(Action::Clear);
        }
    }

    fn resume(session: &LfSessionId) -> Action {
        Action::Resume(
            ["lf", "session", "attach", session.as_str()]
                .map(String::from)
                .into(),
        )
    }

    fn emit(&self, action: Action) {
        let Ok(now) = SystemTime::now().duration_since(UNIX_EPOCH) else {
            return;
        };
        if let Some(sequence) = self.sequence(action, std::process::id(), now.as_secs()) {
            let _ = (&self.stdout).write_all(sequence.as_bytes());
        }
    }

    fn sequence(&self, action: Action, pid: u32, time: u64) -> Option<String> {
        let report = Report {
            pid,
            time,
            action,
            cwd: None,
        };
        let token = self.token.as_bytes();
        report
            .encode(token)
            .filter(|sequence| sequence.len() <= PORTABLE_SEQUENCE_BYTES)
            .or_else(|| {
                Report {
                    action: Action::Clear,
                    ..report
                }
                .encode(token)
            })
    }
}

#[cfg(test)]
mod tests {
    use loopflow_model::program_resume::{verify, Verification};

    use super::*;

    const PID: u32 = 74877;
    const NOW: u64 = 1795543200;

    #[test]
    fn fresh_report_and_clear_are_signed_for_the_same_process() {
        let emitter = Emitter {
            token: "dummy-token-replace-me".into(),
            stdout: tempfile::tempfile().unwrap(),
        };
        let session = LfSessionId::from("session_675c");
        let sequence = emitter
            .sequence(Emitter::resume(&session), PID, NOW)
            .expect("resume report");
        let clear = emitter
            .sequence(Action::Clear, PID, NOW + 1)
            .expect("clear report");
        for (sequence, action, time) in [
            (
                sequence,
                Action::Resume(
                    ["lf", "session", "attach", session.as_str()]
                        .map(String::from)
                        .into(),
                ),
                NOW,
            ),
            (clear, Action::Clear, NOW + 1),
        ] {
            assert!(sequence.len() <= PORTABLE_SEQUENCE_BYTES);
            assert!(!sequence.contains(&emitter.token));
            assert_eq!(
                verify(sequence.as_bytes(), emitter.token.as_bytes(), time, |_| {
                    Some(NOW)
                }),
                Verification::Accept(Report {
                    pid: PID,
                    time,
                    action,
                    cwd: None
                }),
            );
        }
        assert!(!format!("{emitter:?}").contains(&emitter.token));
    }

    #[test]
    fn unreportable_command_clears_the_existing_record() {
        let emitter = Emitter {
            token: "dummy-token-replace-me".into(),
            stdout: tempfile::tempfile().unwrap(),
        };
        for arg in ["a".repeat(2000), "control\ncharacter".into()] {
            let action = Action::Resume(vec!["lf".into(), arg]);
            let sequence = emitter.sequence(action, PID, NOW).expect("clear report");
            assert_eq!(
                verify(
                    sequence.as_bytes(),
                    emitter.token.as_bytes(),
                    NOW,
                    |_| Some(NOW)
                ),
                Verification::Accept(Report {
                    pid: PID,
                    time: NOW,
                    action: Action::Clear,
                    cwd: None
                }),
            );
        }
    }
}
