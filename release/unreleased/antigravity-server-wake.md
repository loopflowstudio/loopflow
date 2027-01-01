### Interactive Antigravity sessions attach to `agy --server`

Interactive Antigravity sessions now start `agy server` when supported and
attach with `agy --server`. Pending steers and notices wake an idle
conversation in place without restarting `agy`, leaving unsent drafts, active
schedule timers, and in-TUI toggles untouched. Existing Antigravity sessions
started before upgrading stay open; quit `agy` and reopen them with `lf resume`
to attach to `agy --server`.

Commands the agent runs inherit the shared daemon's environment. Run
`doppler run` or `uv run` inside tool commands that need secrets or a virtual
environment. Loopflow restores the Session and holder terminal for agent-run
`lf` commands. If you use a custom `LF_HOME`, set it on those commands too.
The next interactive launch tries to start the daemon even after `agy server stop`.
