//! The one `[TARGET]` grammar: a Session ID names a Session, anything else
//! names Work.

/// What a positional TARGET names.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TargetKind {
    Session,
    Work,
}

/// A Session ID is `session_` plus 32 hex digits, or those digits alone.
pub fn classify(target: &str) -> TargetKind {
    let canonical = loopflow_model::id::canonical_session(target);
    if canonical != target || canonical.starts_with("session_") {
        TargetKind::Session
    } else {
        TargetKind::Work
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn session_ids_are_sessions_and_everything_else_is_work() {
        assert_eq!(
            classify("session_852fd804b7fb4dd4bd94c74474b01c9f"),
            TargetKind::Session
        );
        assert_eq!(
            classify("852fd804b7fb4dd4bd94c74474b01c9f"),
            TargetKind::Session
        );
        assert_eq!(classify("47e58e"), TargetKind::Work);
        assert_eq!(classify("platform/sync"), TargetKind::Work);
        assert_eq!(classify("LOO-12"), TargetKind::Work);
    }
}
