# Rust Test Suite

Run focused tests locally (`cargo test -p <crate> --lib <module>::`); CI runs the full matrix.
See `scripts/testing.md` for commands and `scripts/check_rust_test_inventory.py` for standalone test binary registration (`autotests = false`).

## Principles

- Prefer fast decision-row table tests over full-Machine integration tests; add a new row for each new case.
- Every test binary isolates `HOME` and `LF_HOME` under a temp dir (`support`'s ctor); fixtures using `env_clear()` must set `HOME` explicitly so `lf` does not query the OS home.
- Share `loopflow_test_support::env_lock` whenever mutating process environment; pin `LF_BIN` inside the network boundary so installed providers never outrank stand-ins.
- Fixtures launching Task/Wave agents hold a `loopflow_test_support::MachineServer` for their `LF_HOME` (otherwise launch runs `lf install server`).
- Use `TestRepo` (repository-local Git `user.email`) and canonicalize paths on macOS (`/var/folders` vs `/private/var`).
- Use `assert_git_config_unchanged` in `support` to verify mutating CLI entry points leave `.lf/config.yaml` byte-unchanged.
- Use short `/tmp` paths for Unix sockets on macOS to avoid exceeding the socket address length limit.

## Platform & process traps

- **macOS PTY replacement:** exiting a session leader revokes the slave; keep master open, drain output while waiting for exit, then reopen slave by device path.
- **macOS `sshd`:** cannot nest inside Seatbelt (`test_network.py`); run `ssh_shells:: -- --ignored` directly when needed.
- **macOS TLS:** ignores `SSL_CERT_FILE`, so HTTPS reconnect fixtures (`planning_reconnect_tests`) run on Linux CI.
- **Detached groups (`setsid`):** clean up via `end_recorded_processes` in `Drop`. Never `pkill`/`killall` and never spawn synthetic CPU load (`yes`/`stress`) to reproduce races.
- **Rex isolation:** isolate a Rex server, never a second Rex app (`com.superlogical.rex` defaults are not isolated by `HOME`).
