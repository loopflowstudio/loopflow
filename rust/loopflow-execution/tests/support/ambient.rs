use std::ffi::OsString;

/// Execution authority, capture context and host placement inherited by tests launched inside lf.
pub const AMBIENT_TASK_ENV: &[&str] = &[
    "LF_AGENT_OVERRIDE",
    "LF_YOLO_OVERRIDE",
    "LF_CHROME_OVERRIDE",
    // Detached children must use the fixture binary, not the launching agent's installation.
    "LF_BIN",
    "LF_SERVER_STATUS",
    "LF_VIEWER_STREAM",
    "LF_TRACE_ID",
    "LF_PROCESS_ID",
    "LF_CAPTURE_KEY",
    "LF_AGENT_CALLER",
    "LF_AS",
    "LF_EXECUTION_ID",
    "LF_RUN_DIR",
    "LF_GRAPH_ID",
    "LF_WAVE_ID",
    "LF_ACCOUNT_SELECTION",
    // A test run from a Rex terminal must not route in-process openings to that host.
    "REX_SERVER",
    "REX_SESSION",
    "REX_BLOCK",
];

#[derive(Debug)]
pub struct EnvGuard {
    previous: Vec<(String, Option<OsString>)>,
    _lock: loopflow_test_support::EnvLockGuard,
}

impl Default for EnvGuard {
    fn default() -> Self {
        Self::new()
    }
}

impl EnvGuard {
    pub fn new() -> Self {
        Self::clear(AMBIENT_TASK_ENV)
    }

    pub fn clear(names: &[&str]) -> Self {
        let guard = Self::snapshot(names);
        for name in names {
            std::env::remove_var(name);
        }
        guard
    }

    pub fn snapshot(names: &[&str]) -> Self {
        Self {
            _lock: loopflow_test_support::env_lock().lock().unwrap(),
            previous: names
                .iter()
                .map(|&name| (name.to_owned(), std::env::var_os(name)))
                .collect(),
        }
    }
}

impl Drop for EnvGuard {
    fn drop(&mut self) {
        for (name, value) in &self.previous {
            match value {
                Some(value) => std::env::set_var(name, value),
                None => std::env::remove_var(name),
            }
        }
    }
}
