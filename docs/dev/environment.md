# Process Environment

Environment configures a process; it never decides what the process is. Values are verified against the store and filesystem before granting authority.

- `HOME` is not a Machine selector for `lf` (use `LF_HOME`).
- `caller_session_env()` strips parent provider markers across `HarnessKind::ALL` (for example `CLAUDE_CODE_CHILD_SESSION` disables interactive Claude transcripts and `CODEX_SANDBOX` leaks parent sandboxes) while preserving user auth/config variables (`CLAUDE_CONFIG_DIR`, `CODEX_HOME`).

## Terminal-host context

The Machine server waits for the interactive login shell's exports from its
home directory before accepting requests. The probe has no input and a
15-second deadline. If it fails, the server uses its inherited environment.
Both paths keep the tool directories from `os_process::repair_path`.
Restarting the Machine server refreshes the snapshot without changing held
processes.

The terminal registry keeps that snapshot in memory for work sessions and
Desktop shells. It drops `LF_*`, `TERM`, and `COLORTERM` from the snapshot. Each
launch gets the Machine's `LF_HOME` and `LF_BIN` and the holder's
`TERM=xterm-256color` and `COLORTERM=truecolor`. No caller environment travels in
`session.open`. A chat runs in the shell that opens it.

Detached, headless, and held launches scrub exact host-context variable names (`HOST_CONTEXT` in `terminal_host.rs`, including `OSC7577_TOKEN`) rather than prefixes so unrelated variables such as `TMUX_TMPDIR` pass through. Direct interactive chats retain host context, except `OSC7577_TOKEN` inside Git.

`lf` keeps `OSC7577_TOKEN` in memory and writes signed reports directly to the
pane's stdout. Reports bypass diagnostics, JSON, and viewer streams. Tracked
chats inside Git strip the token from their provider's environment, including
the Codex app-server. Standalone interactive chats outside Git pass the token
through to the provider. Self-`exec()` relay paths (`relay_with_preview`,
`replace_view`) keep the token and the same PID. Machine SSH commands and
viewer transports strip the token from their children. Machine forwarding
excludes it from `forward.env`.
