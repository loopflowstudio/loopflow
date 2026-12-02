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
    Log(PathBuf),     // each line kept in the transcript (extension socket)
    Latest,           // the newest line, live ($LF_HOME/steps/<agent>)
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
| OpenCode 2.0.32 | `None` (settled pass 2) | server plugin `session.synthetic({..., resume:false})`; `context_opencode.js` dedups keys like Pi; step ends only | yes, next turn | **probe**: does the TUI render synthetic text? |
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
2. **Claude gauge + OpenCode probe** — built (commit "Show the newest Graph
   step in a Claude work session's status line"). `StepDisplay::Latest` (no
   path); step file `$LF_HOME/steps/<agent>` via `LF_STEP_LINE`; OpenCode
   settled `None` (synthetic is user-role model input). Also fixed pass 1's
   `pi-tui` import that broke the node-run Pi fixtures. Live checks left for
   QA: Claude 2.1.334 draws the two-row status line; the inline Pi renderer.
3. **Docs match the build** — done with pass 2: harness README (Claude
   `Latest`, step file, why OpenCode is `None`), server README (file removed on
   close); `docs/sessions.md` and `.lf/qa/native-conversations.md` already
   matched. `documented_commands::` left to CI.

4. **The run's end, and sends that retry** — next (from the re-review of
   `HEAD`, `scratch/concept-review.html`). Delivers:
   - `current_run` (`harness/step_lines.rs`) appends `<run>/ended` once the
     Graph run ended: the run's outcome and span
     (`LOO-1145 · build (lfp_3f…) · succeeded · 2h 14m`, a stop reads
     `· stopped at gate · …`), worded from the same source the settle update
     reads. `task_step_count` (`loopflow-storage/src/sqlite/task_work.rs`)
     also counts ended runs, or a settle moves nothing and nothing is sent.
     Without this Claude's gauge shows a finished (or never-ending
     `started`) step until the next run — the overnight case this Task is for.
   - `post_steps` (`server/wake.rs`) records counts only after `show_steps`
     returns `Ok`, so a refused Pi post retries on the 60 s pass.
   - Step files are swept by listing `$LF_HOME/steps/` against the open step
     conversations, not the in-memory map; a restart cleans leftovers.
   - `step_line` moves out of `steer_markers` (hook notification files) to
     sit with the step-line writer; `Endpoints`' doc drops "for an idle
     conversation" (`loopflow-storage/src/steer.rs:29`).
   - Tests: extend the two watcher tests — settling sends one more line,
     rewrites the step file, still exactly one update steer and one wake; a
     refused post is resent on the next pass; a stray step file is removed.
   Teaches: whether the outcome wording can be shared with the settle update
   without a second renderer.

   Review choices taken headless (recommended; reversible): Claude's bar
   rests on the run's outcome until the next run (passed over: clear it at
   settle — hides how the night went); Pi's log gets the run-end line too,
   one short repeat of the settle message (passed over: gauge only — the log
   then stops at the last step). Dropped: joining `claude_args`' status-line
   install with `step_display` (threads endpoints into settings for no
   visible gain).

## Exclusions

Desktop's Task views (already show live steps); conductor notices for
child Tasks (steps inside a run are not news to a parent); waking of any
kind.

## Deferred findings

- **Codex and OpenCode in-pane lines.** Both would put step text in the
  model's context (`thread/inject_items`; `session.synthetic` as a user-role
  message). Takes: a Task per client once it gains a display-only surface.
- **Antigravity display surface.** None exists today; a separate Task
  could look for an agy-side extension point when one ships. Takes: a
  probe of agy's extension API, nothing in lf until it exists.

## What goes

#2037's quiet mid-run rule stays. The rename removes the `Idle` names from
the reach types. Nothing else is replaced.
