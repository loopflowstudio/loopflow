Before this branch, a server restart or Machine outage could end a Desktop terminal, drop Chat's place, or leave a pane needing Refresh session to recover. Now the last screen, scrollback, selection, focus, and drafts stay in place while Desktop reattaches to the same terminal.

<!-- loopflow:task-pr-context:start -->
> [!NOTE]
> **Task:** [Keep reading, copying, drafts and focus usable through Desktop reconnect · LOO-796](https://linear.app/loopflow/issue/LOO-796/keep-reading-copying-drafts-and-focus-usable-through-desktop-reconnect)
> **PR lifecycle:** Merge delivers the code. Record independent later work as Tasks and comments; complete the delivered outcome.
<!-- loopflow:task-pr-context:end -->

## What changes

### User interface changes

- **TUI and Shell panes** show a one-line **Reconnecting…** bar over the retained screen. Scrollback, selection, and focus survive, and copy and Find keep working. Keystrokes typed during the outage are discarded, not replayed.
- **Retry connection** reattaches the same terminal. If the Session's terminal has been replaced, the reconnect refuses and the pane shows ended instead of attaching a different process.
- **Ended Shell** keeps its final screen under **New shell** or **Reattach**. An ended Session pane keeps its last screen until you switch to Chat or leave the pane.
- **Chat** keeps its transcript, draft, and attachments through a disconnect. A stale transcript is marked **As of**, and steering pauses until the stream returns.
- **Companion Changes, Files, Workflow, and Pages** keep the content they last loaded. A failed refresh adds an inline notice with **Retry** above that content.
- **Paused or ended terminals** accept ⇧PageUp and ⇧PageDown (page scroll, or extend a selection), plus ⌘Home, ⌘End, ⌘A, ⌘F, and ⌘E.
- **CLI attach:** `lf open` and `lf shell` relay through the same reconnect path, so an interrupted attach now retries too.
- **Commands:** none added, removed, or renamed.
- **Delivers:** LOO-796, keep reading and copying while a connection is down.

### Model changes

- Tables: 135 → 135
- Columns: 1221 → 1221
- Storage `pub fn`s (non-test): 1328 → 1328
- SQL call sites outside `loopflow-storage`: 55 in 15 files → 55 in 15 files

No tables or columns are added or dropped, and there are no `-- leaving:` marks or migrations.

### Why it is built this way

- **Rust relay.** `relay_socket` takes a `TicketView` (Shell or Session) and a reconnect closure. A `Connector` enum (Local, Remote, Shell) owns the attach, so the retry loop consumes one result. The Session ticket carries Work and Machine, so a reconnect reaches the same Session. `missing_resource` replaces two ad hoc NotFound checks. Changing how Work or Machine reach the routing step means changing that closure too.
- **Ghostty pane.** `GhosttyTerminalView` is now a plain struct, with the `NSViewRepresentable` conformance in an extension. The surface pool no longer discards a view when its child exits. A child exit marks the view ended and keeps the screen; only an explicit release frees it.
- **Read-only gate.** While a terminal does not accept input, only Ghostty bindings run. Selection is not cleared, and the input method is not fed.
- **`ReadingView`.** A shared wrapper that keeps mounted content on refresh failure and shows the notice above it.

### Risks and limits

- A reconnect can only reattach the original owner. If the ownership check is wrong, a pane will sit in ended rather than reattach.
- Keystrokes typed during an outage are dropped by design. A half-typed command in a TUI or Shell pane is lost.
- Coverage is in the Swift and Rust test targets. It does not include a real Machine outage.

### Post-merge checks not yet run

- While `lf resume` is streaming, restart the server (`lf install`) and confirm the TUI pane resumes at the same scrollback position.
- Drop a Machine's network during a Chat reply and confirm the draft survives.
- Watch for panes stuck on **Reconnecting…** after automatic retries stop, and for a false **Session ended** after a normal provider exit.

### CI repair

`failedSetupDoesNotRegisterOnWorkRefresh` now waits for each subscription to report the setup outage, then exposes the ready server and checks that both subscriptions recover without another install attempt. The old test waited for the persistent subscriptions to end and timed out in `macos / swift-test`.
