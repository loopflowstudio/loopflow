# Process Environment

Environment configures a process; it never decides what the process is. Values are verified against the store and filesystem before granting authority.

- `HOME` is not a Machine selector for `lf` (use `LF_HOME`).
- `caller_session_env()` strips parent provider markers across `HarnessKind::ALL` (for example `CLAUDE_CODE_CHILD_SESSION` disables interactive Claude transcripts and `CODEX_SANDBOX` leaks parent sandboxes) while preserving user auth/config variables (`CLAUDE_CONFIG_DIR`, `CODEX_HOME`).

## Terminal-host context

The Machine server waits for the interactive login shell's exports from its
home directory before accepting requests. The probe has no input and a
15-second deadline. If it fails, the server uses its inherited environment.
Both paths keep the tool directories from `os_process::repair_path`.
Running `lf server restart` refreshes the snapshot without changing held
processes.

The terminal registry keeps that snapshot in memory for work sessions and
Desktop shells. It drops `LF_*`, `TERM`, and `COLORTERM` from the snapshot. Each
held launch gets the Machine's `LF_HOME` and `LF_BIN` and the holder's
`TERM=xterm-256color`, `COLORTERM=truecolor`, and `TERM_PROGRAM=ghostty`.
No caller environment travels in `session.open`. A chat runs in the shell
that opens it.

Held terminals default `PI_CLIPBOARD_OSC52=1` for [cross-Machine copy](../surfaces.md#copy-in-terminal-panes).
An explicit Machine or launch setting wins, including `0` to opt out.
Loopflow never invents `SSH_*` or multiplexer markers to enable copying.

Detached, headless, and held launches scrub exact host-context variable names (`HOST_CONTEXT` in `terminal_host.rs`) rather than prefixes so unrelated variables such as `TMUX_TMPDIR` pass through. Direct interactive chats retain host context.
