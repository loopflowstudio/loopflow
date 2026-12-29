# Held-terminal viewer protocol revision 5

Update Loopflow Desktop, Loopflow Mobile, the CLI, and connected remote Machine
servers together (`lf install` locally and `lf machine update <name>` for each
added remote Machine). Held-terminal viewer protocol revision 5 adds
server-pushed `Event::Title` and `Request::Placement` frames and is not
reversible once released. No SQLite migration or `lf server` RPC revision bump
is required.

- **Local held sessions:** running agents stay alive in their holders across
  `lf install`. Already-open local terminal views detect the revision change,
  re-exec onto the installed `lf`, and repaint cleanly.
- **Remote views and Mobile:** remote views (`lf open` to another Machine or
  `lf --machine`) require matching revision-5 builds on both ends. Loopflow
  Mobile must be updated alongside the server so its terminal stream decodes
  `Event::Title` instead of disconnecting on a sequence gap.
- **Live titles:** local and remote cmux tabs/workspaces, tmux windows, and Rex
  window labels now rename from server-pushed title events without local
  viewers opening SQLite, and detach/exit lines reflect `lf session rename`.
