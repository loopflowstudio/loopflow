//! Bounded retries for read-only GitHub operations. Never wrap provider writes.
use std::thread;
use std::time::Duration;

use crate::ops::{OpsError, OpsResult};

pub(super) fn retry_read<T>(
    operation: &str,
    mut read: impl FnMut() -> OpsResult<T>,
) -> OpsResult<T> {
    for attempt in 1..=3 {
        match read() {
            Ok(value) => return Ok(value),
            Err(error) => {
                let retryable = matches!(&error, OpsError::Io(e) if e.kind() == std::io::ErrorKind::TimedOut)
                    || matches!(&error, OpsError::CommandFailed { stderr, .. } if transient(stderr));
                let cause = if retryable {
                    "transient transport failure"
                } else {
                    "read failed"
                };
                tracing::warn!(operation, attempt, cause, "GitHub read failed");
                if !retryable || attempt == 3 {
                    // Transport stderr can contain signed URLs or credentials.
                    return Err(OpsError::Message(format!(
                        "{operation}: {cause} after {attempt} attempt(s)"
                    )));
                }
                thread::sleep(Duration::from_secs(attempt));
            }
        }
    }
    unreachable!("three attempts always return")
}

fn transient(stderr: &str) -> bool {
    let text = stderr.to_ascii_lowercase();
    [
        "read timeout",
        "timeout awaiting response headers",
        "client.timeout exceeded",
        "context deadline exceeded",
        "i/o timeout",
        "operation timed out",
        "connection reset",
        "unexpected eof",
        "http 502",
        "http 503",
        "http 504",
    ]
    .iter()
    .any(|message| text.contains(message))
}

#[cfg(test)]
mod tests {
    use super::{retry_read, transient};
    use crate::ops::OpsError;

    #[test]
    fn retries_only_transient_reads() {
        for failure in [
            "HTTP 502: Bad Gateway",
            "error downloading artifact: error writing zip archive: read tcp: read: operation timed out",
        ] {
            let mut attempts = 0;
            let result = retry_read("checks", || {
                attempts += 1;
                if attempts == 1 {
                    Err(OpsError::CommandFailed {
                        command: "gh".into(),
                        stderr: failure.into(),
                    })
                } else {
                    Ok("same head")
                }
            })
            .unwrap();
            assert_eq!(result, "same head");
            assert_eq!(attempts, 2);
        }
        for text in [
            "HTTP 401",
            "HTTP 403",
            "artifact not found",
            "malformed JSON",
            "unknown failure",
        ] {
            assert!(!transient(text));
        }
    }

    #[test]
    fn exhaustion_is_an_error_and_does_not_expose_urls() {
        let mut attempts = 0;
        let error = retry_read::<()>("download", || {
            attempts += 1;
            Err(OpsError::CommandFailed {
                command: "gh".into(),
                stderr: "read timeout https://secret.example".into(),
            })
        })
        .unwrap_err()
        .to_string();
        assert_eq!(attempts, 3);
        assert!(!error.contains("secret"));
    }
}
