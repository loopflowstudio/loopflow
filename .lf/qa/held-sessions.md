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

Drive `lf resume --task <id>` with `pty-drive.py`. Set `TERM=xterm-256color`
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
- Wire: send the `hello.json` fixture, then a `session.open` request with the
  full envelope; `progress` lines precede the `response`. For Desktop's
  encoding, `swift build --target Loopflow` (~2 min), then compile a probe
  with `swiftc -I swift/.build/debug/Modules probe.swift
  swift/.build/debug/Loopflow.build/*.o` that prints
  `ServerClientMessage.request(... .sessionOpen ...)` lines and feeds replies
  to `ServerMessage(line:)`.
- Environment: start the disposable server with `SHELL` pointing at a stub
  login shell that exports `QA_SNAPSHOT=at-boot` before running its `-c` command.
  Check `!printenv QA_SNAPSHOT` inside the stand-in. Change the stub and restart
  the server to see the new value in the next launch.

Antigravity (`agy`) idle wake needs a signed-in provider that reports idle;
an unauthenticated one cannot reach it.
