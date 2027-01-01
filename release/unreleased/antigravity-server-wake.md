### Interactive Antigravity sessions attach to `agy --server`

Quit and reopen existing Antigravity sessions with `lf resume` to use the
shared server. After the first turn, steers and notices can wake the open
terminal without interrupting drafts or timers. Each interactive launch
tries to start the daemon, even after `agy server stop`.

Commands the agent runs inherit the daemon's environment. Run `doppler run`
or `uv run` inside tool commands that need secrets or a virtual environment.
If you use a custom `LF_HOME`, set it on agent-run `lf` commands so Loopflow
can identify the Session and holder terminal.
