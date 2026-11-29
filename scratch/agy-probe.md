# Antigravity 1.5.20 wake probe

November 29, 2026. Ran the installed `agy` in disposable workspaces and
PTYs. Prompts went through `-i` and workspace hooks. Continuation used
`--conversation`. The one typed draft stayed unsubmitted.

- An idle `agy` handled SIGTERM and exited with status 0 in 0.11–0.21 s
  across the initial, resume, and resumed-turn processes. A fresh PTY
  showed the first prompt about 0.23 s after starting the resumed process.
- A separate Mac probe left the master open. After the first process
  exited, the old slave descriptor answered `ENOTTY` to `tcsetattr`.
  Reopening the same slave device gave the replacement process its
  controlling terminal via `setsid` and `TIOCSCTTY`. On that PTY, exit
  took 0.97 s, the next input painted 1.27 s later, and the turn settled
  6.32 s after SIGTERM. Keep the master and reopen the slave after exit.
- `agy --conversation <id> -i <text>` kept the conversation ID. Its first
  prompt displayed both lines verbatim. The transcript recorded one
  `USER_INPUT` with source `USER_EXPLICIT`. The model answered
  `CEDARQUARTZ`, a word provided only in the earlier process's turn.
- `PreInvocation` injecting `userMessage` displayed the full hook text on
  screen. The model answered `ZIRCONMOTH` as the hook requested. The
  transcript recorded a `USER_INPUT` with source `SYSTEM_SDK`. The
  following `Stop`'s `lastUserInput` was the hook message. Match stops to
  their conversation and process, since that field can change inside a
  turn. Send only the steer text as `userMessage` and keep the context
  block in a `systemMessage`. Account for `SYSTEM_SDK` in the transcript
  reader, which currently treats each `USER_INPUT` as a turn start.
- A sandboxed `sleep 18` started with `WaitMsBeforeAsync: 100` produced
  `Stop(fullyIdle: false)` after the model's initial reply. After the
  command finished, agy invoked the model again at `invocationNum: 0`
  and reported `Stop(fullyIdle: true)`.
- The visible draft disappeared after SIGTERM and `--conversation`
  without `-i`. A direct Antigravity chat wake therefore discards the
  draft under the chosen design. Held work sessions still need the
  input guard.

Current chat endpoints from launch code. Claude sets
`crossSessionInbound: "accept"` only on managed launches. OpenCode and Pi
only open a wake socket for a work session. Codex opens the private
app-server only on managed launches. Antigravity reaches only a held
terminal today. Bare chat hooks read steers from the store and omit
server turn reporting.

Relevant source paths are `harness/context.rs`, `harness/codex.rs`, and
`harness/antigravity.rs` in `rust/loopflow-execution/src/`.
[CLI command reference](https://antigravity.google/docs/cli/reference/),
[hooks](https://antigravity.google/docs/hooks.md).
