# LOO-1184 · Step posts in the Task conversation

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
(`task_updates::write`, `server/wake.rs`). Posts never wake, never claim a
steer, and never reach the model where the harness can keep them out of
its context.

## Source of truth

Step facts already recorded: `GraphExecution.steps` (`loopflow-storage/src/graph_process.rs`),
rendered through `GraphStepProcess::position()` ("implement · pass 2",
`loopflow-storage/src/execution.rs:265`). Nothing new describes a step; a
post is a rendering of a step start or end the store already has.

The `task_updates` revision already moves on step facts
(`harness/README.md` § Task updates), so the Machine server's watcher
(`Watcher::read` in `server/wake.rs`) already runs at every step change.
#2037 only made `task_updates::write` stay quiet mid-run.

New state: one cursor per Session, `agent_sessions.posted_through`
(epoch ms of the newest step start/end shown). One additive migration.
A server restart forgets nothing; a conversation that was closed when steps
moved is posted only steps after it reopened (its launch sets the cursor
to now — the settle update and the Task history in its prompt cover the
rest).

## How each harness shows a line (findings, 2026-12-02, installed versions)

| Harness | Mechanism | Turn? | Model sees it? | Status |
|---|---|---|---|---|
| Pi 1.6.0 | extension `pi.appendEntry("loopflow-step", data)` + `registerEntryRenderer`: "durable TUI-only content that should not be sent to the LLM" (`docs/extensions.md:1629`) | no | no | documented; build it |
| OpenCode 2.0.32 | server plugin `session.synthetic({..., resume: false})` — "admit synthetic session input and schedule execution unless resume is false"; OpenCode itself uses it for Plan-mode reminders and background-command notices | no | yes, next turn | TUI may hide synthetic text (server README: "OpenCode's TUI shows the answer but not the message that caused it") — **probe** |
| Codex 0.172.0 | app-server `thread/inject_items`: "Append raw Responses API items to the thread history without starting a user turn" | no | yes, next turn | no notification is emitted for injected items, so the attached TUI may not render it — **probe** |
| Claude 2.1.334 | no supported no-turn insertion: inbox `priority` is `now`/`next`/`later`, all run turns (`passive` queue items are internal). Closest free equivalent: per-launch `statusLine` with `refreshInterval` (schema: "Re-run the status line command every N seconds in addition to event-driven updates") | no | no | documented; build it |
| Antigravity 1.5.21 | no known display path; the holder owns the PTY but writing into agy's TUI corrupts it | — | — | **probe**; fallback below |

**Claude (decision, made for review):** the launch's `--settings`
(`harness/context.rs::claude_args`) gains
`statusLine: {type: "command", command: "<lf> __status-line …", refreshInterval: 10}`
for Task conversations. `lf __status-line` reads Claude's stdin JSON, runs
the person's own effective `statusLine` command (user → project → local
settings, same stdin, same cwd) and prints its output first, then one line:
the Task's live step (`LOO-1145 · implement · pass 4 · running 12m`, or the
settled outcome). A person's status line is never replaced. Passed over:
showing step lines as a hook `systemMessage` at the next boundary — free,
but silent until someone types, which is the problem being solved.
This is a live line, not scrollback; the brief allows the closest free
equivalent where no line is possible.

**Fallback for any harness whose probe fails:** the same status reading
through whatever free surface the harness has, else posts shown at the
next boundary as user-visible hook output (Claude/Codex `systemMessage`,
never `additionalContext`). Desktop and `lf task status` already show each
live step and keep doing so.

**Model visibility:** where a harness can only post model-visible text
(OpenCode, Codex if their probes pass), posts are coalesced: one line per
step end (start lines skipped), so a 50-step run adds ~50 short lines to
the next turn's input, never a turn. #2037's saving was 399 turns; this
costs zero.

## Design

- **Harness interface** (`loopflow-harness/src/lib.rs`): one requirement,
  `step_posts(&self) -> StepPosts`, an enum:
  `Entry` (push a display line to the live client: Pi, and OpenCode/Codex
  per probe), `StatusLine` (Claude), `NextBoundary` (fallback).
  A test over `HarnessKind::ALL` asserts each member's visible outcome, so
  a new harness cannot omit it.
- **Rendering** (`harness/task_posts.rs`, beside `task_updates.rs`):
  `posts(store, task, since_ms) -> Vec<StepPost>` from
  `task_progress_records`; `StepPost { at, run, line }`. One renderer for
  every surface, including `__status-line`'s live line.
- **Delivery** (`server/wake.rs`): after the watcher's revision moves, for
  each *open* interactive Task conversation (live AgentProcess, idle or
  mid-turn) whose harness posts `Entry`, send posts newer than
  `posted_through` on the reach it already has (Pi/OpenCode wake socket
  gains `{"thread","post":[lines]}` → answer `posted`; Codex
  `thread/inject_items` on its app-server), then advance the cursor. A
  failed send leaves the cursor; the next revision retries. Never claims
  steers, never calls `record_woken`.
- **Plugins:** `context_pi.mjs` registers the entry renderer and handles
  `post`; `context_opencode.js` handles `post` with `synthetic({resume:false})`.

## Absent and error states

- No Graph, or the Task has no conversation open: nothing posted.
- Server down: posts wait; the cursor catches up on the next reading
  (bounded: at most the steps since the cursor, coalesced to one line per
  step).
- `__status-line` when the store is unreadable: prints the person's line
  only (recording gap in `logs/lf.log`, never an error in the pane).
- A chat (not a work session) gets no posts, matching how chats get Task
  updates only on their next turn.

## Operational boundary

The watcher already runs per revision move; adding posts costs one
`task_progress_records` read per open Task conversation per step change
(steps are minutes apart). `__status-line` runs every 10 s per open Claude
Task conversation: one indexed read of the Task's latest run, target
< 50 ms, checked with `EXPLAIN QUERY PLAN` on a 10k-Task store.

## Acceptance check

`cargo test -p loopflow-execution --lib harness::task_posts::` and
`server::wake::tests::` with a fixture Task conversation per harness: a
three-step run posts start/end lines in order with pass numbers and the run
id; `has_undelivered_steers` stays false and `record_woken` is never
called until the run settles; settling still writes exactly one update
steer and one wake.

## Demo

Run `lf task run <id>` on a two-pass loop Graph with the Task's Pi
conversation open in Desktop: step lines appear in the Pi transcript as
the Graph moves, the token counter does not move, and one wakeup turn
arrives at the end. Same run with a Claude conversation open: its status
line ticks through `implement · pass 1 … pass 2` under the person's own
status line.

## Passes

1. **Probe and prove the line (could sink the plan).** Drive the real
   Codex TUI + app-server, OpenCode TUI, and agy with a fixed-text post on
   an idle conversation and record what each shows, and whether a turn
   started (token usage unchanged). Build `StepPosts`, `task_posts`, the
   cursor migration and Pi's `appendEntry` path end to end. Shows: a Pi
   conversation receiving step lines with zero turns. Settles each
   **probe** row above to `Entry` or the fallback.
2. **Claude status line** with the chained person's command, and the
   remaining `Entry` harnesses per pass 1. `HarnessKind::ALL` test.
3. **Docs:** `harness/README.md` § Task updates and server README §
   Waking an idle conversation describe posts; `.lf/qa/native-conversations.md`
   gains the overnight-loop check.

## Exclusions

Desktop's Task views (already show live steps); conductor notices for
child Tasks (unchanged: steps inside a run are not news to a parent);
waking behaviour of any kind.

## What goes

Nothing is replaced: #2037's quiet mid-run rule stays. If pass 1 finds a
harness's earlier no-turn attempt in history, it is removed here.
