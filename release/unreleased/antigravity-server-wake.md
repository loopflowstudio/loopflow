### Interactive Antigravity sessions attach to `agy --server`

Interactive Antigravity sessions now start `agy server` when supported and
attach with `agy --server`. Pending steers and notices wake an idle
conversation in place without restarting `agy`, leaving unsent drafts, active
schedule timers, and in-TUI toggles untouched. Existing Antigravity sessions
started before upgrading stay open; quit `agy` and reopen them with `lf resume`
to attach to `agy --server`.

Under `agy --server`, commands the agent runs inherit the shared `agy server`
daemon's environment rather than the launching terminal's. Loopflow restores
its own Session context so agent-run `lf` commands still resolve the Session
and holder terminal, but per-shell exports (`doppler run` secrets, activated
virtualenvs, `direnv` variables) do not reach tool commands in server-attached
sessions. Run `doppler run` or `uv run` inside tool commands instead of
wrapping `lf -a agy`.
