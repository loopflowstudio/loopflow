# LOO-1184 · Step lines in the Task conversation

## Outcome

A person leaves a Task conversation open while its Graph loops overnight
(LOO-1145 ran ~50 steps). Coming back, the conversation shows each step
change, and no model turn was spent on any of them:

```
LOO-1145 · build (lfp_3f…) · implement · pass 4 started
LOO-1145 · build (lfp_3f…) · implement · pass 4 succeeded · 18m
LOO-1145 · build (lfp_3f…) · loop-or-next · pass 4 started
```

The one real wakeup when the run settles stays exactly as #2037 left it
(`task_updates::write`, `server/wake.rs`). Step lines never wake, never
claim a steer, never call `record_woken`, and never reach the model where
the harness can keep them out of its context.

## Concepts (after concept review, 2026-12-02)

The review found "post" covered two features a person tells apart: a
**log** they scroll back through (Pi transcript) and a **gauge** showing
where the run is now (Claude status bar). The design names what the person
sees, per harness:

```rust
// loopflow-execution/src/harness/mod.rs, beside today's idle_reach
/// What a person sees of the Task's steps in this conversation.
enum StepDisplay {
    Log(Reach),       // each line kept in the transcript
    Latest(PathBuf),  // the newest line, live
    None,             // Desktop and `lf task status` only
}
trait Launcher { fn step_display(&self, endpoints: &Endpoints) -> StepDisplay; }

struct StepLine { key: String /* run/step/phase */, text: String }
```

- **One sentence.** The line is built from the function `lf task status`
  already uses (`GraphStepProcess::position()`,
  `loopflow-storage/src/execution.rs`; `task_row.rs:175`,
  `task_updates.rs:96`), extended with started/ended and duration. One Rust
  renderer for the log, the gauge and the settle update.
- **No cursor, no migration.** Each line carries `key = run/step/phase`.
  On any `task_updates` revision move the server sends the *current run's*
  lines to each `Log` conversation; the receiver drops keys its transcript
  already holds (Pi: its session entries). Server restarts and socket
  blips need nothing extra. `agent_sessions.posted_through` is dropped.
- **Reach is not about idleness.** `IdleReach` / `IdleEndpoints` /
  `idle_reach` become `Reach` / `Endpoints` / `reach` across `steer.rs`,
  `engine/steer.rs`, `server/wake.rs` and each launcher: step lines go to
  busy conversations through the same endpoints. The wake path keeps its
  idle filter; only the names move.
- **Gauge is a file.** For `Latest`, the server writes the newest line to a
  file in the conversation's capture directory at each step. Claude's
  per-launch status line command is a cheap read of that file (no store,
  no SQLite every 10 s).

## Per harness (installed versions, 2026-12-02)

| Harness | StepDisplay | Mechanism | Model sees it? | Status |
|---|---|---|---|---|
| Pi 1.6.0 | `Log` | extension `pi.appendEntry("loopflow-step", data)` + `registerEntryRenderer` ("durable TUI-only content that should not be sent to the LLM", `docs/extensions.md:1629`); `post` message on the existing wake socket beside today's `sendMessage` path in `context_pi.mjs` | no | documented; build |
| Claude 2.1.334 | `Latest` | per-launch `statusLine {type: command, refreshInterval: 10}` in `--settings` (`harness/context.rs::claude_args`); command prints the person's own status line, then the step file | no | documented; build |
| OpenCode 2.0.32 | `Log` if probe passes, else `None` | server plugin `session.synthetic({..., resume:false})`; `context_opencode.js` dedups keys like Pi; step ends only | yes, next turn | **probe**: does the TUI render synthetic text? |
| Codex 0.172.0 | `None` | `thread/inject_items` exists, but Codex has no in-client extension to drop held keys (a `Log` would need the cursor back) and items reach the model | — | decided for review |
| Antigravity 1.5.21 | `None` | holder owns the PTY; writing into agy's TUI corrupts it | — | settled |

Desktop and `lf task status` already show each live step for every harness.

## Decisions made headless (for review; also in `scratch/questions.md`)

1. **Reopened conversation replays the current run** (review question 1,
   option a). Scrollback reads as one continuous log; ≤ one run, ~50–100
   short lines. Passed over: "only steps after reopening" (the earlier
   plan) — it needed the cursor column and leaves a hole in the log.
2. **Codex `None`; OpenCode `Log` only if its TUI shows synthetic text,
   step ends only** (question 2). Passed over: Codex `Log` via
   `inject_items`, which brings back a cursor for model-visible text.
3. **Claude chains the person's status line** (question 3, option a): the
   command runs their effective `statusLine` (user → project → local
   settings, same stdin and cwd) first, then the step line; a person's
   line is never replaced. Passed over: no status line for Claude
   (steps only in Desktop and the settle update). Passed over earlier:
   hook `systemMessage` at the next boundary — silent until someone types.

## Absent and error states

- No Graph, or no conversation open: nothing sent. A step file with no
  run prints nothing after the person's line.
- Server down: lines wait; the next revision move sends the current run's
  lines and receivers dedup.
- Step file unreadable or missing: the status line prints the person's
  line only, never an error in the pane.
- A chat (not a work session) gets no lines, matching how chats get Task
  updates only on their next turn.

## Operational boundary

Per step change: one `task_progress_records` read per Task with an open
`Log`/`Latest` conversation, one socket message per `Log` conversation,
one small file write per `Latest` one. Steps are minutes apart. Claude's
10 s tick reads a file; no lf process opens the store.

## Acceptance check

`cargo test -p loopflow-execution --lib harness::` for a `HarnessKind::ALL`
test asserting each member's `StepDisplay` (Claude is `Latest`, agy and
Codex `None`), so a new harness must choose. `server::wake::tests::` with a
fixture Task conversation: a three-step run sends start/end lines in order
with pass numbers and the run id; a resend after a simulated restart adds
no duplicate in Pi's fixture; `has_undelivered_steers` stays false and
`record_woken` is not called until the run settles; settling still writes
exactly one update steer and one wake.

## Demo

`lf task run <id>` on a two-pass loop Graph with the Task's Pi conversation
open in Desktop: step lines appear in the Pi transcript as the Graph moves,
the token counter does not move, one wakeup turn arrives at the end. Same
run with a Claude conversation open: its status bar ticks through
`implement · pass 1 … pass 2` under the person's own status line.

## Passes

1. **Pi log end to end** — built (see commit "Show Graph step lines in Pi work
   sessions"). `StepDisplay::Log(PathBuf)` carries the wake socket, not
   `Log(Reach)`: only a socket takes posts. The server gates posts on
   `task_step_count` per agent (in memory), on every watcher reading, so a newly
   opened conversation gets the run within a minute without a revision move.
   Real Pi 1.6.0 probe: an `appendEntry` + `registerEntryRenderer` line from a
   `pi-tui` import draws in the live TUI with no turn. Line wording settled:
   `<ID> · <graph> (<run id>) · <step[ · pass N]> started` / `… <outcome> · <dur>`.
2. **Claude gauge + OpenCode probe.** Server writes the step file;
   `statusLine` in `claude_args` with the chained person's command.
   Probe OpenCode's TUI with a fixed synthetic post on an idle session
   (token usage unchanged?) and settle its row to `Log` or `None`.
3. **Docs match the build.** Written ahead (2026-12-02):
   `docs/sessions.md` (Graph steps bullet), `rust/loopflow-execution/src/harness/README.md`
   § Step lines, `rust/loopflow/src/server/README.md` § Waking an idle
   conversation, `.lf/qa/native-conversations.md` § Step lines over a looping
   run. They list OpenCode as `None` and name Claude's file `step-line` in the
   capture directory; if the OpenCode probe passes, move it to the Pi row in
   the harness table and the user bullet. Fix the line wording in all three
   once pass 1 settles it.

## Exclusions

Desktop's Task views (already show live steps); conductor notices for
child Tasks (steps inside a run are not news to a parent); waking of any
kind.

## Deferred findings

- **Antigravity display surface.** None exists today; a separate Task
  could look for an agy-side extension point when one ships. Takes: a
  probe of agy's extension API, nothing in lf until it exists.

## What goes

#2037's quiet mid-run rule stays. The rename removes the `Idle` names from
the reach types. Nothing else is replaced.
