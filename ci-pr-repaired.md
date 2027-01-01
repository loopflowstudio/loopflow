Before, opening a Session that was running in another terminal silently stopped that terminal, and finishing or abandoning a Task could close a shell or conversation someone was still looking at. Now a take-over needs an explicit `--take-over`, and a Task's terminals stay open until the last viewer leaves.

<!-- loopflow:task-pr-context:start -->
> [!NOTE]
> **Task:** Never close held Session or shell terminals while a terminal viewer is attached · ae6928
> **PR lifecycle:** Merge delivers the code. Record independent later work as Tasks and comments; complete the delivered outcome.
<!-- loopflow:task-pr-context:end -->

## What changes

- **Take-over is opt-in.** `session.open` takes a required `take_over` flag. With `false`, opening a Session whose unshared client is running returns `conflict` with `reason: take_over_required` and the exact commands to run. Only `lf resume <session> --take-over` passes `true`. Desktop, Mobile, `lf open`, recovery, and wake always pass `false`, so they leave the other client running.
- **Fork and take-over are separate choices.** `lf resume <session> --fork` starts a new Session and leaves the other client running. Unsent text in the other terminal is lost on take-over; the docs say so.
- **Consent does not persist.** `--take-over` is appended only from the current invocation, never from a saved viewer command. Any proxied resume is checked under the launch lock before Task setup or a fresh thread can replace the provider, so a refusal is not recorded as a start failure.
- **Viewers hold Task terminals.** Workspace shells count like Session terminals: an attached viewer keeps the shell and the checkout through completion and abandonment. Completion waits about 15 minutes after the last viewer leaves and for live work to settle. Abandonment closes unviewed terminals immediately. Closing a shell tab or unassigning the Task still ends the terminal at once.
- **Close notices carry a cause, not text.** `CloseNotice` takes a `CloseCause` (`task_completed`, `task_abandoned`, `shell_closed`, `task_unassigned`). The host decides whether a viewer can defer it and replies `Busy` when one can. A viewer that reattaches after a server restart gets a 10-second grace window before cleanup proceeds.
- **Wire.** Protocol revision 75 → 76 and held-terminal revision 5 → 6. Clients and servers must update together; older clients receive `incompatible`. The release note is `release/unreleased/protocol-76-session-open-take-over.md`.

### User interface changes

- Commands: adds `lf resume <session> --take-over`. `lf open`, Desktop, and Mobile now refuse an unshared live Session instead of taking it over, and point to `--take-over` or `--fork`.
- Views: Desktop and Mobile show the take-over refusal with both commands. The Shell dock keeps a viewed shell open through Task completion and abandonment.

### Model changes

Schema and SQLite migrations are unchanged (no migration file). `scripts/model_size.py`, base → branch:

- tables: 136 → 136
- columns: 1227 → 1227
- storage `pub fn`s (non-test): 1356 → 1357 (adds `terminal_viewer_hold`)
- SQL call sites outside `loopflow-storage`: 55 → 55 in 15 files

No `-- leaving:` marks were added.

### Risks and limits

- Exact protocol match: a mixed install fails at handshake rather than degrading.
- Checkouts with an attached shell viewer now stay until that viewer leaves, so a forgotten hidden pane can delay a finished Task's cleanup. Troubleshooting now explains the **Retained by an open Task terminal viewer** message.
- Abandoned Tasks can wait on Workspace shell jobs to settle before cleanup runs (`Waiting for Workspace shell jobs to settle`).

### Walkthrough (from the diff; not run)

In one terminal, start `lf <skill>` on a Task. In another, run `lf resume <session>`: it returns `take_over_required` and leaves the first terminal running. Run `lf resume <session> --take-over` to stop the first client and continue here.

## Untried after merge

- Desktop on a Mac that sleeps with a shell open across a Task completion: confirm the checkout survives until the pane closes, then is removed about 15 minutes later.
- Mixed-version Desktop and server: confirm the `incompatible` message is clear.

### CI repair

- Breakpoint Graph fixtures now record the stopped Claude process before assigning it to the Session. The stored exit survives attachment projection, so the breakpoint wakes the stopped Session.
- The abandoned-shell transport test waits for the server's startup pruning pass before making the checkout eligible for cleanup. This removes the race for the worktree lease.
- The wake test uses the built fixture CLI, and the live provider-switch tests pass `--take-over` explicitly.
