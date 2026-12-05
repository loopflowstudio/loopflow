# End-to-End Suites

Run targeted E2E scripts only when changing the boundary they exercise:

- `tests/e2e/test_smoke.sh` — CLI smoke check (runs in CI)
- `tests/e2e/test_sync_safety.sh` — rebase/sync safety
- `tests/e2e/linear_oauth.py`, `install_bootstrap.py`, `codex_terminal.py`, `idle_wake.py`, `hold_tui.py`, `capture_history.py` — live/provider integration harnesses

## Environment quirks

- macOS ignores `SSL_CERT_FILE` for platform TLS, so HTTPS reconnect tests (`planning_reconnect_tests`) run on Linux CI (`--add-host api.linear.app:127.0.0.1`).
- Codex silently skips hooks on untrusted threads; OpenCode 2 requires auth config outside the built-in `opencode` provider.
- Installation isolation cannot rely on `HOME` alone because `getpwuid` reads the OS account home (use a disposable container via `scripts/test_task_installation.py`).
