# Process Environment

Environment configures a process; it never decides what the process is. Values are verified against the store and filesystem before granting authority.

- `HOME` is not a Machine selector for `lf` (use `LF_HOME`).
- `caller_session_env()` strips parent provider markers across `HarnessKind::ALL` (for example `CLAUDE_CODE_CHILD_SESSION` disables interactive Claude transcripts and `CODEX_SANDBOX` leaks parent sandboxes) while preserving user auth/config variables (`CLAUDE_CONFIG_DIR`, `CODEX_HOME`).

## Terminal-host context

A work session runs in its Machine server's environment: the server process's
variables minus `LF_*`, `TERM` and `COLORTERM`, plus `LF_HOME`/`LF_BIN`, built once in
`session_runtime::start_locked` for every start. The server starts without shell
startup files, so that is `HOME`, the `PATH` from `os_process::repair_path`, and
little else. The holder sets `TERM=xterm-256color` and `COLORTERM=truecolor`. A chat runs in the shell that opens it.

Detached, headless, and held launches scrub exact host-context variable names (`HOST_CONTEXT` in `terminal_host.rs`) rather than prefixes so unrelated variables such as `TMUX_TMPDIR` pass through. Direct interactive chats retain host context.
