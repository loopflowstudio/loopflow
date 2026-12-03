Read when the change touches `lf steer` receipts or when a running step reads a steer.

# Steer receipts against real readers

Private Machine as in [server.md](server.md), branch `lf` copied out of
`target/`, `default_agent: claude`, and one stand-in `claude` serving every
reader. Use a fixture environment free of credentials because the stand-in
records its environment for the hook replay.

```sh
#!/bin/sh
env > /tmp/lf-qa-<tag>/env-$$.txt        # macOS `ps -E` shows no env for /bin/sh
case "$*" in
  *"auth status"*) echo '{"loggedIn":true}'; exit 0;;
  --version) echo '2.1.300 (Claude Code)'; exit 0;;
esac
cat > /dev/null      # a step's -p stdin stays open; a held conversation's prompt file ends
exec sleep 100000    # so the Task conversation stays live too
```

Each reader, from the repository with stdin closed:

- Task conversation: `lf task checkout <task>` warms it. A steer while its
  provider is down answers `is set to reopen` and reopens it.
- Running step: `.lf/graphs/live.yaml` with `- step: implement` then
  `- interactive: demo`, `.lf/skills/implement.md`, committed; then
  `lf task run <task> live`. `lf task interrupt <task>` stops it, `lf task pause`
  pauses it.
- Waiting at an interactive step: `graph: qa` (`- cmd: help task`,
  `- interactive: demo`) and `lf task create '<words>' --run --json`.
- Extra Task chats: a `pty.fork()` driver running `lf -a claude default
  '<title>'` in the Task checkout, detached with `os.setsid()`; kill the
  driver to end the chat.

To see the step actually read what the receipt promised, run its PostToolUse
command from the hook settings file under `$LF_HOME/hook-settings/` (or
`lf __context-block --moment steer`) with the env file the stand-in wrote and a
hook payload on stdin. The first payload's `session_id` binds the native
conversation: every later call must send the same one, or it logs `steers
unread … Context callback names native conversation …` and delivers nothing.
The shell prefix exits early when `$LF_STEER_SEEN` is newer than the steer
markers; call `lf __context-block` directly to skip it. `lf session steers
<session> --json` shows each steer's `delivered_at` and the `pending` count.

To hold the window after the step's Session exists and before its agent is
live, have the stand-in block at `--version` while a marker file exists
(`while [ -f $W/hold-version ]; do sleep 1; done`): `touch` it before
`lf task run`, `rm` it to let the step go live. The receipt should name the
starting step once, with its ID first in `delivery.sessions`. The execution
receipt test covers the forecast before a step has a Session.

From a Task checkout with a stopped Task Graph, run another Graph whose first
step is interactive with `lf -i graph <graph>` in a PTY. Steer the Task from a
second invocation. Check that the interactive step comes before the next
worker forecast and that the Task conversation follows.
Rename the step's Session with an embedded control or Unicode line separator
and check that both the plaintext and JSON sentences escape it. Build the name
with Python (`"\x1b[31m \u009b"`): rename refuses a line feed, and a raw
`\x9b` byte is not UTF-8, so `lf` panics reading its arguments.
