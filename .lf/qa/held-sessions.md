Read when the change touches how a work session starts in the terminal holder: `session.open`, startup progress, exit settlement, recovery or the work session's environment.

# Held work sessions

Use a private home and server as in `server.md`, with `HOME`, `LF_HOME`,
`LF_BIN`, `CLAUDE_CONFIG_DIR` and `CODEX_HOME` all under one `mktemp -d`, and
`PATH=$QA/bin:/usr/bin:/bin:/opt/homebrew/bin`. Copy `claude-standin.py` to
`$QA/bin/claude` and the branch `lf` to `$QA/bin/lf`. A work session gets the
server's environment, so export these before `env -u SHELL lf server run`, not
before `lf resume`. With the disposable `HOME` and no `SHELL`, the server keeps
the inherited environment. A disposable repo with a bare `origin` and
`planning: {provider: git, personal: true}` in `.lf/config.yaml` is enough;
`lf task create '<words>' --json < /dev/null` files the Task.

Drive `lf resume --work <id>` with `pty-drive.py`. Set `TERM=xterm-256color`
for the viewer: with the agent shell's `TERM=dumb` the startup spinner and
progress lines are suppressed and look missing. For timing, read raw PTY
chunks rather than the stripped screen.

- Direct launch: `ps -o pid,ppid,command` shows the provider's parent is
  `lf holder run` (one holder per build hosts every terminal).
- Second viewer: run two `pty-drive.py` at once; both show the same reply.
- Server restart and upgrade: `kill -TERM` the server, `rm` + copy a new
  `lf`, start it again; old terminals stay on the old build's holder and
  still attach. Codex's app-server is the server's child and reparents to 1;
  quitting the TUI ends it through `attachment.lifeline`.
- Failures: a stand-in `claude` that writes to stderr and exits nonzero shows its stderr and
  `claude exited with N.`; removing `claude` gives the install hint.
  The server's recovery pass later restarts such a Session once its provider
  exists.
- Wire: `lf server status` prints the socket; `python3 -I
  .lf/qa/session-open-wire.py <socket> '<request>'` sends the Desktop hello and
  one `session.open` with the full envelope, using the checked-in schema's
  revision. `progress` lines precede the
  `response`. `"settings": "yolo: false\n"` drops
  `--dangerously-skip-permissions` from the started provider; a non-mapping is
  `invalid`, an unknown key `unavailable`. Joining a running terminal sends no
  `progress`. For Desktop's
  encoding, `swift build --target Loopflow` (~2 min), then compile a probe
  with `swiftc -I swift/.build/debug/Modules probe.swift
  swift/.build/debug/Loopflow.build/*.o` that prints
  `ServerClientMessage.request(... .sessionOpen ...)` lines and feeds replies
  to `ServerMessage(line:)`.
- Environment: start the disposable server with `SHELL` pointing at a stub
  login shell that exports `QA_SNAPSHOT=at-boot`, then `exec /bin/sh -c` its
  last argument (the server passes `-ilc` as one flag, so a stub matching `-c`
  alone never prints the environment and every launch falls back).
  Check `!printenv QA_SNAPSHOT` inside the stand-in. Change the stub and restart
  the server to see the new value in the next launch. A stub that sleeps 25 s
  shows the fallback: opens wait on "Preparing conversation" until the 15 s
  deadline, `lf.log` warns "Using inherited environment", and `PATH` is the
  repaired one.
- Wave context: `lf task create '<words>' --wave <name>` (the global `--wave`
  before `task create` is ignored); the GOAL arrives in the SessionStart hook
  context.

Antigravity (`agy`) idle wake needs a signed-in provider that reports idle;
an unauthenticated one cannot reach it.

## A conversation from another Claude account

Claude stamps each transcript with a `session-owner` line naming the stored
login's account and organization. Check the organization through
`storedLoginOrganizationUuid` in `claude auth status --json`.
`.claude.json`'s `oauthAccount` can name a different account. Compare
hashes without printing the UUIDs.

Use a disposable Claude config and transcript with a real signed-in Claude
in place of the stand-in. No second login is needed. Start a Task conversation
with `lf resume --work <id>`, `/exit` it, and rewrite its transcript's
`session-owner` lines with a different account and organization. Reopen with
`lf resume --work <id>`.
Claude shows "This session belongs to another account" at once. `lf steer`
says it will read the steer when you send a message, and `lf session steers`
keeps it pending. "Copy to … and continue", then Continue, makes the in-place
copy. Look for the new `sessionId` and the old one in `formerNames` in
`$CLAUDE_CONFIG_DIR/sessions/<pid>.json`. The copy's first hook moves
`agent_sessions.provider_thread`. In `lf session card <session-id> --json`, check
`.session.transition` for a `started` transition within the same agent process.
The waiting steer arrives on the copy.

On Claude 2.1.337, "Don't ask again" for an unrestricted login-to-login move
instead keeps the original conversation ID and records the move in
`approvedAccountMoves`. A subsequent steer should wake that same conversation
and be marked delivered without changing the main login’s config.
