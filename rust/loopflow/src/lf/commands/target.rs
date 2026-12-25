//! The one `[TARGET]` grammar: a recorded Session ID or provider conversation
//! ID names a Session, anything else names Work.

/// What a positional TARGET names.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TargetKind {
    Session,
    Work,
}

/// A Session ID is `session_` plus 32 hex digits, or those digits alone.
pub fn classify(target: &str) -> TargetKind {
    let hex = target.strip_prefix("session_").unwrap_or(target);
    if hex.len() == 32 && hex.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        TargetKind::Session
    } else {
        TargetKind::Work
    }
}

/// `classify`, plus the Sessions this Machine recorded under a provider
/// conversation ID, so `usage`, `open` and `steer` reach the same Session.
/// A store that cannot be read leaves the target Work.
pub fn resolve(target: &str) -> TargetKind {
    if classify(target) == TargetKind::Session {
        return TargetKind::Session;
    }
    let found = loopflow_execution::runtime::block_on(async {
        let store = super::session::open_shared_store().await?;
        loopflow_execution::ops::session::session_by_id(&store, target).await
    });
    match found {
        Ok(Some(_)) => TargetKind::Session,
        _ => TargetKind::Work,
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
