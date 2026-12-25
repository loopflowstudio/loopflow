# LOO-796 · Keep reading, copying, drafts and focus usable through Desktop reconnect

Design, 2026-12-25, at `b2a9dbae8c`. Additive series: one keystone PR for this Task, follow-ups named at the end.

## Where things stand

The brief was written 2026-11-07. Everything it builds on has merged (#1813, #1812, #1839, #1858, #1865, #1866); LOO-593, LOO-812 and LOO-774 are completed. **LOO-779 and LOO-719 were abandoned**, so nobody owns the native restoration matrix the brief defers to. Desktop has also moved since: a Session pane is Chat by default with TUI as a mode, and each Task has a Shell dock.

The relay already recovers in place. `SessionConnectionProofTests.nativeOpeningAndRecovery` proves it for one bare terminal view: same surface, same frame, screen kept, input typed during the outage discarded and never replayed, provider launched once. That proof stands; nothing below touches the relay, the owner, or the input acceptance boundary.

The gaps are one layer up, in the page around the terminal. All of these are **read from code, not yet reproduced**:

1. **A server blip destroys an open Session TUI.** Link loss → the fleet watch yields `unavailable` → `WorkStore.markFleetCached` marks every Machine cached → `WorkSessionPresentation.canOpenTerminal` is false → `showsTerminal` false → `WorkPage`'s `terminals` set empties → `WorkSessionDeckStore.retain` releases the surface (relay detached, surface destroyed 500 ms later) and removes the address from `terminalModes`. The pane becomes Chat and stays Chat after the server returns. Scrollback, selection and focus are gone while the relay underneath would have reconnected.
2. **Session watches stop after a slow restart.** `observeSession`, the transcript tail and chat continuity use `ServerWatchRetry.afterBaseline`, which retries once, 100 ms after loss. If that reopen fails (server still down), the stream ends. The transcript stays stale until someone presses Retry; `WorkPage.read` drops `readings[address]`, which removes the pane entirely in a Workspace selection.
3. **The Shell pane replaces its output** with `StateView("Shell unavailable")` or `"Shell ended"`. A shell also never pauses input or shows the connection bar: its status channel is a second `ServerConnection` owned by the dock, so the view's own `serverConnection` is nil.
4. **Keyboard reading is gated on permission to send.** While paused, mouse selection, wheel scroll, ⌘C, ⌘F and ⌘E work; every Ghostty binding key (page/prompt scroll, select all, extend selection) is refused by `guard connectionAcceptsInput` in `performKeyEquivalent` and `keyDown`.
5. **Changes, Diff and file panes blank on a failed reload**: `changes = .loading` then `.loading.failed(…)`, and the view renders `failure` before `value`.

Chat itself is in good shape: `Reading.failed` keeps the last good transcript, the banner reads "As of 14:02:11 · Nothing here says it stopped", the reading place persists, and the draft lives in `SessionChatModel` (in memory, text mirrored to the server by `SessionContinuityController`).

## What to build

One rule, applied to every pane: **what is on screen is decided by what the person chose and what has been read; staleness only changes what can be started or sent.** A stale reading never unmounts, swaps, blanks or refocuses a pane. Each pane says its own state in one line above retained content.

The five states and where each is said (existing copy kept):

| State | Terminal (TUI, Shell) | Chat | Files / Changes |
|---|---|---|---|
| current | nothing | nothing | nothing |
| connecting | connection bar, relay's message | "Waking Machine…" / wake notice | "Reading…" only when nothing is retained |
| stale | bar: "Reconnecting… Input paused; last screen may be stale." | banner: "As of …" + reason + Retry | `InlineCallout` over last good content + Retry |
| ended | bar: "Session ended." / "Shell ended" + New shell, final screen kept | ended-headless footer | — |
| held elsewhere | existing "Sized by … · N views"; a draft held by another seat stays the continuity notice | same | — |

## Demo

On the Dev build, one Task with a Session in TUI mode scrolled up mid-scrollback with a selection, a second Session in Chat with a half-typed draft carrying a quote and an `@file`, the Shell dock open, and Changes showing a diff.

1. `lf server stop`. Nothing moves. The TUI and Shell show the reconnecting bar; Chat shows "As of …". ⇧PageUp scrolls the TUI, ⌘C copies the selection, the diff selection copies, typing continues in the composer.
2. Replace the server binary and start it (`lf install server` on a rental or the fixture server — never the live Machine). Bars and banners clear on their own. Same scroll row, same selection, same first responder, draft and attachments intact, pane still TUI.
3. Open the Session from a second viewer and take control; Desktop shows who sizes it and keeps reading. What returns input to Desktop is open (questions.md 3).
4. End the Session's process. The final screen stays readable under "Session ended."

## Data structures

No new types. Three corrections to existing ones:

- `WorkSessionPresentation`: split *may start a terminal* from *shows one*.
  `canOpenTerminal` (unchanged: live report, wakeable, interactive) gates entering TUI. `showsTerminal = mode == .tui && (canOpenTerminal || holdsTerminal)`, where `holdsTerminal` is `deck.surfaces.hasSurface(address.terminal)`. The header keeps its mode switch under the same condition.
- `ServerWatchRetry`: Session reading, transcript tail and continuity move to `.persistent()`. `ServerLink.lines` takes the retry policy. If no caller of `.afterBaseline` remains, delete the case.
- `Reading`: file panes use `reading.failed(reason)` so `value` survives, and never pass through `.loading` once a value exists.

## Key functions

- `WorkSessionDeckStore.retain(_:)` — releases only for a deliberate leave (page switch, mode change) or a Session absent from a **fresh** projection. A cached report releases nothing.
- `WorkPage.read(_:)` — keeps `readings[address]` on failure and records `errors[address]`; the persistent watch clears it.
- `LiveWorkTransport.observeSession` — `readings(…, retry: .persistent())`; the `failure != ServerLink.disconnected` filter goes.
- `SessionTranscriptStore.follow` — persistent tail; `reconnecting(generation:)` must stay idempotent across repeated attempts (one checkpoint, one continuity restart per outage).
- `GhosttyMetalView.createSurface` — open the status channel for `.shell` as well as `.session`; `WorkShellDockView` reads `deck.surfaces.connectionReading(for:)`. The terminal stays mounted for `unavailable` and `ended`; `StateView` remains only when no surface exists.
- `GhosttyMetalView.performKeyEquivalent` / `keyDown` — while paused, a key that is a Ghostty binding still runs; text, IME, paste and clear stay refused. Ghostty's own read-only mode (already toggled by `showConnection`) is the guard against PTY writes. **Check first** in the pinned Ghostty that read-only refuses `text:`/`csi:`/`esc:` binding actions; if it does not, run only scroll, jump and selection actions through `performBinding`.
- `WorkChangesView` (file list and diff body), `WorkSourceView`, files tree — render `value` whenever present, `InlineCallout` for `failure`.

## Constraints

- No second reconnect path. The relay and `ServerLink` stay the only things that reconnect; the page only stops reacting destructively.
- Never launch a replacement provider, take a newer claim, or resend. `restoreInputFocus` already refuses to take first responder from another control; keep that.
- LOO-776's input acceptance boundary and #1866's attachment changes are untouched.
- Shared `Loopflow/` types that Mobile reads (`Reading`, `ServerWatchRetry`, `SessionChatModel`) keep their meaning; Mobile's renderer is not redesigned.
- No draft sync, duplicate suppression or event replay is added.

## Verify

Headless, each failing before its slice:

- `WorkDesktopTerminalTests`: mount a TUI pane on `WorkFixtureTransport`, yield a fleet `unavailable`, then live. Expect `hasSurface` true throughout, same surface incarnation, mode still `.tui`, first responder unchanged.
- `LiveWorkTransportTests` / `SessionTranscriptStoreTests` with `LocalServerFixture`: stop the server for longer than one retry, restart. Expect a fresh Session reading and transcript with no `retry()` call, `readings` never empty.
- Extend `SessionConnectionProofTests`: scroll to top and select before `server.stop()`; during the outage ⇧PageUp moves the viewport, ⌘C fills the pasteboard, typed text is discarded; after recovery the viewport row and selection are unchanged. Read the **viewport**, not the active screen, and wait on a rendered frame rather than a sleep.
- `WorkShellDockTests`: `unavailable` and `ended` keep the terminal view mounted.
- `SessionChatViewTests`: across `failed` → `available` with an unchanged tail, scroll target, composer text, attachments and focus are identical; no row identity changes.
- Run `commandBlockClickAndCopy` and `typingAfterKeyboardRestore` as they are. A failure is either a defect here (fix it) or a test reading the wrong screen (fix the read); assertions are not weakened.

Then the demo above on the Dev build, with screenshots.

## Delete — do not maintain

- The dock-owned `ServerConnection` in `WorkShellDockView` and its `LF_SERVER_STATUS` env plumbing (survives: `ServerConnection` itself, the Close-shell gating).
- `StateView("Shell unavailable")` / `StateView("Shell ended")` as replacements for a live surface.
- `readings.removeValue(forKey:)` on failure in `WorkPage.read`.
- The `disconnected` special-casing in `observeSession` / `observeSteer`, and `.afterBaseline` if unused.
- `terminalModes.remove` on a staleness-driven `retain`.

## Slices, riskiest first

1. TUI pane survives a stale fleet (`showsTerminal`, `retain`) with its test. The keystone edge.
2. Persistent Session, transcript and continuity watches; `WorkPage.read` keeps last good.
3. Shell status channel moves into the view; shell and ended terminals keep their screen.
4. Reading keys while paused, after the Ghostty read-only check.
5. File panes keep last good content.
6. Composed proof and the two optional native checks; demo on the Dev build.

Roughly 400–600 lines with tests; one PR.

## Follow-ups, not in this PR

- **Device-local draft on the Mac.** Today a Desktop quit loses attachments and any text typed while offline. Saving the draft beside mode and place in `SessionChatStateStore` fixes that, but a restored draft that another seat already claimed and sent would be a duplicate send; it needs the confirmed draft revision saved with it and a flush when a submission begins.
- The native restoration matrix LOO-779 owned has no owner.

## Visual Intent

- **Chrome budget.** No new chrome. One state line per pane, in the slot each pane already has (terminal connection bar, chat banner, `InlineCallout`). The Shell pane's full-body `StateView` is removed whenever a surface exists.
- **Hierarchy.** Retained content dominates; the state line is metadata above it and never outranks the pane header. Healthy is silent.
- **Surfaces and themes.** `InlineCallout` for retained-content reads, `StateView` only for an empty pane, the existing terminal connection bar on the terminal background. No new colour; stale uses the existing warning ink, never green.
- **Visual verification.** Add stale-TUI, stale-Shell, ended-Shell and stale-Changes fixtures to the screenshot catalog; inspect in Loopflow Dark, Loopflow Light and Terracotta.
