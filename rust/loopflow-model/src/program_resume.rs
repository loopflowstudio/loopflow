//! Program Resume revision 0.6 (OSC 7577).
//! https://www.superlogical.com/rex/docs/build/program-resume

use std::collections::BTreeMap;
use std::fmt::Write;
use std::path::Path;
use std::str::{self, FromStr};

use base64::engine::general_purpose::{STANDARD, STANDARD_NO_PAD};
use base64::Engine;
use sha2::{Digest, Sha256};
use subtle::ConstantTimeEq;

const PREFIX: &str = "\x1b]7577;";
const ST: &str = "\x1b\\";
const MAX_SEQUENCE_BYTES: usize = 8192;
const MAX_ARGS: usize = 64;
const TIME_WINDOW_SECONDS: u64 = 60;
const KEYS: &[&str] = &["pid", "time", "argv", "cwd", "clear", "need", "mac"];

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Report {
    pub pid: u32,
    pub time: u64,
    pub action: Action,
    pub cwd: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum Action {
    Resume(Vec<String>),
    Clear,
}

#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum Verification {
    Ignore,
    Reject { pid: Option<u32> },
    Accept(Report),
}

impl Report {
    /// Encode one complete sequence, when the report fits the parser bound.
    pub fn encode(&self, token: &[u8]) -> Option<String> {
        if self.pid == 0 || self.time == 0 || !valid_cwd(self.cwd.as_deref()) {
            return None;
        }

        let mut sequence = format!("{PREFIX}pid={}:time={}", self.pid, self.time);
        match &self.action {
            Action::Resume(argv) => {
                if !valid_argv(argv)
                    || argv.iter().map(String::len).sum::<usize>() > MAX_SEQUENCE_BYTES
                {
                    return None;
                }
                sequence.push_str(":argv=");
                for (index, arg) in argv.iter().enumerate() {
                    if index != 0 {
                        sequence.push(',');
                    }
                    STANDARD.encode_string(arg, &mut sequence);
                }
            }
            Action::Clear => sequence.push_str(":clear=1"),
        }
        if let Some(cwd) = &self.cwd {
            if cwd.len() > MAX_SEQUENCE_BYTES {
                return None;
            }
            sequence.push_str(":cwd=");
            STANDARD.encode_string(cwd, &mut sequence);
        }
        let mac = hex::encode(digest(&sequence.as_bytes()[PREFIX.len()..], token));
        write!(sequence, ":mac={mac}{ST}").expect("formatting into a String succeeds");
        (sequence.len() <= MAX_SEQUENCE_BYTES).then_some(sequence)
    }
}

/// Verify one complete sequence. The terminal supplies its last accepted time
/// for the claimed owner and decides whether to act on a verified report.
pub fn verify(
    sequence: &[u8],
    token: &[u8],
    now: u64,
    last_accepted_time: impl FnOnce(u32) -> Option<u64>,
) -> Verification {
    let Some((body, time)) = authenticate(sequence, token, now) else {
        return Verification::Ignore;
    };
    let mut pids = values(body, b"pid=").map(positive_decimal::<u32>);
    let pid = pids
        .next()
        .flatten()
        .filter(|pid| pids.all(|other| other == Some(*pid)));
    if let Some(pid) = pid {
        if last_accepted_time(pid).is_some_and(|last| time < last) {
            return Verification::Ignore;
        }
        if let Some((action, cwd)) = parse_fields(body) {
            return Verification::Accept(Report {
                pid,
                time,
                action,
                cwd,
            });
        }
    }
    Verification::Reject { pid }
}

fn authenticate<'a>(sequence: &'a [u8], token: &[u8], now: u64) -> Option<(&'a [u8], u64)> {
    if sequence.len() > MAX_SEQUENCE_BYTES {
        return None;
    }
    let body = sequence.strip_prefix(PREFIX.as_bytes())?;
    let signed = body
        .strip_suffix(ST.as_bytes())
        .or_else(|| body.strip_suffix(b"\x07"))?;
    let mut parts = signed.rsplitn(2, |byte| *byte == b':');
    let mac = parts.next()?.strip_prefix(b"mac=")?;
    let body = parts.next()?;
    if mac.len() != 64
        || !mac
            .iter()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(b))
    {
        return None;
    }
    let mut expected = [0; 32];
    hex::decode_to_slice(mac, &mut expected).ok()?;
    if !bool::from(digest(body, token).ct_eq(&expected)) {
        return None;
    }
    // Every claimed time must pass freshness checks. Duplicate keys are
    // rejected in parse_fields, after checking the oldest against replay.
    let mut earliest = None;
    for value in values(body, b"time=") {
        let time = positive_decimal(value)?;
        if now.abs_diff(time) > TIME_WINDOW_SECONDS {
            return None;
        }
        earliest = Some(earliest.map_or(time, |prior: u64| prior.min(time)));
    }
    Some((body, earliest?))
}

fn digest(body: &[u8], token: &[u8]) -> [u8; 32] {
    let mut sha = Sha256::new();
    sha.update(body);
    sha.update(b":");
    sha.update(token);
    sha.finalize().into()
}

fn values<'a>(body: &'a [u8], prefix: &'static [u8]) -> impl Iterator<Item = &'a [u8]> {
    body.split(|byte| *byte == b':')
        .filter_map(move |pair| pair.strip_prefix(prefix))
}

fn positive_decimal<T: FromStr>(bytes: &[u8]) -> Option<T> {
    if !matches!(bytes.first(), Some(b'1'..=b'9')) || !bytes.iter().all(u8::is_ascii_digit) {
        return None;
    }
    str::from_utf8(bytes).ok()?.parse().ok()
}

fn parse_fields(body: &[u8]) -> Option<(Action, Option<String>)> {
    let mut fields = BTreeMap::new();
    for pair in str::from_utf8(body).ok()?.split(':') {
        let (key, value) = pair.split_once('=')?;
        if key.is_empty()
            || !key.bytes().all(|b| b.is_ascii_lowercase())
            || !value
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"_.,+/=-".contains(&b))
            || key == "mac"
            || fields.insert(key, value).is_some()
        {
            return None;
        }
    }

    if fields
        .get("need")
        .is_some_and(|need| need.split(',').any(|key| !KEYS.contains(&key)))
    {
        return None;
    }

    let cwd = match fields.get("cwd") {
        Some(value) => Some(decode_text(value)?),
        None => None,
    };
    if !valid_cwd(cwd.as_deref()) {
        return None;
    }
    let action = match (fields.get("argv").copied(), fields.get("clear").copied()) {
        (Some(value), None) => {
            let argv = value
                .splitn(MAX_ARGS + 1, ',')
                .map(decode_text)
                .collect::<Option<Vec<_>>>()?;
            if !valid_argv(&argv) {
                return None;
            }
            Action::Resume(argv)
        }
        (None, Some("1")) => Action::Clear,
        _ => return None,
    };
    Some((action, cwd))
}

fn decode_text(value: &str) -> Option<String> {
    let encoding = if value.ends_with('=') {
        &STANDARD
    } else {
        &STANDARD_NO_PAD
    };
    String::from_utf8(encoding.decode(value).ok()?).ok()
}

fn valid_text(text: &str) -> bool {
    !text.chars().any(char::is_control)
}

fn valid_argv(argv: &[String]) -> bool {
    argv.len() <= MAX_ARGS
        && argv.first().is_some_and(|command| {
            Path::new(command).is_absolute()
                || (!command.is_empty()
                    && !command.starts_with('-')
                    && !command.contains(['/', '\\'])
                    && !matches!(command.as_bytes(), [b'a'..=b'z' | b'A'..=b'Z', b':', ..]))
        })
        && argv.iter().all(|arg| valid_text(arg))
}

fn valid_cwd(cwd: Option<&str>) -> bool {
    cwd.is_none_or(|cwd| Path::new(cwd).is_absolute() && valid_text(cwd))
}

#[cfg(test)]
mod tests {
    use super::*;

    const TOKEN: &[u8] = b"dummy-token-replace-me";
    const NOW: u64 = 1795543200;
    const PID: u32 = 74877;

    fn sign(body: &str) -> String {
        let mac = hex::encode(digest(body.as_bytes(), TOKEN));
        format!("{PREFIX}{body}:mac={mac}{ST}")
    }

    fn verify_at_now(sequence: &str) -> Verification {
        verify(sequence.as_bytes(), TOKEN, NOW, |_| None)
    }

    fn resume(argv: &[&str]) -> Action {
        Action::Resume(argv.iter().map(|arg| (*arg).into()).collect())
    }

    #[test]
    fn published_rev_06_vectors_round_trip() {
        for (pid, action, cwd, signed_body) in [
            (
                PID,
                resume(&["nvim", "-S", "/home/user/.local/state/nvim/sessions/8f2c1d.vim"]),
                None,
                "pid=74877:time=1795543200:argv=bnZpbQ==,LVM=,L2hvbWUvdXNlci8ubG9jYWwvc3RhdGUvbnZpbS9zZXNzaW9ucy84ZjJjMWQudmlt:mac=9dbb99bfb856749a87563839d7ce9062818d78cf25909db93f309e0cd3b1909b",
            ),
            (
                PID,
                Action::Clear,
                None,
                "pid=74877:time=1795543200:clear=1:mac=c30603369f98fef581a4098be889175b0c74f0641e49f8b25f4326cb38f97c93",
            ),
            (
                PID,
                resume(&["lazygit"]),
                Some("/home/user/src/project".into()),
                "pid=74877:time=1795543200:argv=bGF6eWdpdA==:cwd=L2hvbWUvdXNlci9zcmMvcHJvamVjdA==:mac=35cb909805c380336efd3689a125acc774a9dec8422a1d21492ebec06ca758e1",
            ),
            (
                90412,
                resume(&["resume-wrap", "ssh", "devbox"]),
                None,
                "pid=90412:time=1795543200:argv=cmVzdW1lLXdyYXA=,c3No,ZGV2Ym94:mac=e76149d0ba54a83570ffab0583867dacdfa23928ba9d18604f0badea88b62b65",
            ),
        ] {
            let report = Report { pid, time: NOW, action, cwd };
            let sequence = format!("{PREFIX}{signed_body}{ST}");
            assert_eq!(report.encode(TOKEN).as_deref(), Some(sequence.as_str()));
            assert_eq!(verify_at_now(&sequence), Verification::Accept(report));
        }
    }

    #[test]
    fn unverifiable_reports_do_not_consult_records() {
        let valid = sign(&format!("pid={PID}:time={NOW}:argv=bnZpbQ=="));
        let (_, mac_and_terminator) = valid.rsplit_once(":mac=").expect("signed report");
        let invalid = [
            format!(
                "{PREFIX}pid={PID}:time={NOW}:argv=bnZpbQ==:mac={}{ST}",
                "0".repeat(64)
            ),
            format!("{PREFIX}pid={PID}:time={NOW}:argv=bnZpbQ=={ST}"),
            format!(
                "{PREFIX}mac={}:pid={PID}:time={NOW}:argv=bnZpbQ=={ST}",
                &mac_and_terminator[..64]
            ),
            format!(
                "{PREFIX}pid={PID}:time={NOW}:argv=bnZpbQ==:mac={}1{ST}",
                &mac_and_terminator[..64]
            ),
            format!(
                "{PREFIX}pid={PID}:time={NOW}:argv=bnZpbQ==:mac={}g{ST}",
                "0".repeat(63)
            ),
            format!("{PREFIX}?{ST}"),
            valid.trim_end_matches(ST).to_owned(),
            valid.replace("bnZpbQ==", "c2g="),
            sign(&format!("pid={PID}:time=1000000000:argv=bnZpbQ==")),
            sign(&format!("pid={PID}:argv=bnZpbQ==")),
            sign(&format!("pid={PID}:time=0{NOW}:clear=1")),
            sign(&format!("pid={PID}:time=18446744073709551616:clear=1")),
            sign(&format!("pid={PID}:time={NOW}:time=x:clear=1")),
            sign(&format!(
                "pid={PID}:time={NOW}:clear=1:extra={}",
                "a".repeat(MAX_SEQUENCE_BYTES)
            )),
        ];
        let unseen = |_| panic!("an unverifiable report consulted the terminal's records");
        for sequence in invalid {
            assert_eq!(
                verify(sequence.as_bytes(), TOKEN, NOW, unseen),
                Verification::Ignore
            );
        }
        assert_eq!(
            verify(valid.as_bytes(), b"another-token", NOW, unseen),
            Verification::Ignore
        );
    }

    #[test]
    fn authenticated_malformed_reports_reject_for_their_owner() {
        for fields in [
            "argv=Li9ydW4uc2g=",
            "argv=bnZpbQ==:clear=1",
            "argv=bnZpbQ==:cwd=cHJvamVjdA==",
            "argv=bnZpbQ==:need=later",
            "argv=bnZpbQ==:need=argv,",
            "argv=bnZpbQ==:cwd=",
            "argv=bnZpbQ==:other=a:other=b",
            "argv=bnZpbQ==:other=value!",
            "argv=bnZpbQ==:Other=x",
            "argv=bnZpbQ==:other",
            "argv=bnZpbQ==:mac=earlier",
            "argv=",
            "argv=bnZpbQ=",
            "argv=bnZpbQ===",
            "argv=bnZpbQ==,!",
            "argv=bnZpbQ==,/w==",
            "argv=bnZpbQ==,Cg==",
            "argv=bnZpbQ==,fw==",
            "argv=bnZpbQ==,woU=",
            "argv=LXNo",
            "argv=YVxi",
            "argv=QzpzaA==",
            "other=x",
            "clear=0",
            &format!("time={NOW}:clear=1"),
            &format!("pid={PID}:clear=1"),
            &format!("argv=bnZpbQ=={}", ",".repeat(MAX_ARGS)),
        ] {
            let sequence = sign(&format!("pid={PID}:time={NOW}:{fields}"));
            assert_eq!(
                verify_at_now(&sequence),
                Verification::Reject { pid: Some(PID) },
                "{fields}"
            );
        }
        for owner in [
            "",
            "pid=0:",
            "pid=01:",
            "pid=4294967296:",
            "pid=-1:",
            "pid=1:pid=2:",
        ] {
            assert_eq!(
                verify_at_now(&sign(&format!("{owner}time={NOW}:clear=1"))),
                Verification::Reject { pid: None },
            );
        }
    }

    #[test]
    fn replay_window_precedes_rejection_and_allows_equal_times() {
        for (offset, accepted) in [
            (-61, false),
            (-60, true),
            (0, true),
            (60, true),
            (61, false),
        ] {
            let time = NOW.checked_add_signed(offset).expect("time in range");
            let sequence = sign(&format!("pid={PID}:time={time}:clear=1"));
            assert_eq!(
                matches!(verify_at_now(&sequence), Verification::Accept(_)),
                accepted
            );
        }
        let sequence = sign(&format!("pid={PID}:time={NOW}:clear=1"));
        let same_owner = |pid| (pid == PID).then_some(NOW);
        assert!(matches!(
            verify(sequence.as_bytes(), TOKEN, NOW, same_owner),
            Verification::Accept(_)
        ));
        let newer = |pid| (pid == PID).then_some(NOW + 1);
        assert_eq!(
            verify(sequence.as_bytes(), TOKEN, NOW, newer),
            Verification::Ignore
        );
        let invalid = sign(&format!("pid={PID}:time={NOW}:clear=0"));
        assert_eq!(
            verify(invalid.as_bytes(), TOKEN, NOW, newer),
            Verification::Ignore
        );
    }

    #[test]
    fn accepts_bel_unpadded_arguments_extensions_and_large_elements() {
        let body =
            format!("argv=L3Vzci9iaW4vc2g,,w6k:time={NOW}:extra=x:need=argv,cwd:pid={PID}:cwd=Lw");
        let sequence = sign(&body).replace(ST, "\x07");
        assert_eq!(
            verify_at_now(&sequence),
            Verification::Accept(Report {
                pid: PID,
                time: NOW,
                action: resume(&["/usr/bin/sh", "", "é"]),
                cwd: Some("/".into()),
            })
        );
        let long_arg = "a".repeat(2000);
        let mut argv = vec!["lf".into(), long_arg];
        argv.resize(MAX_ARGS, String::new());
        let report = Report {
            pid: PID,
            time: NOW,
            action: Action::Resume(argv),
            cwd: None,
        };
        let sequence = report.encode(TOKEN).expect("large argument fits parser");
        assert_eq!(verify_at_now(&sequence), Verification::Accept(report));
    }
}
