Leaving Chat for another Work, Session, or TUI used to drop the exact line you were reading, because the offset was only saved when entering TUI. Quick switches could also unmount the first layout before the restore landed, and the view would jump back to the last message. Now the same line returns at the same height after those switches.

<!-- loopflow:task-pr-context:start -->
> [!NOTE]
> **Task:** Save Chat viewport across panel switches and unmounts · eb3867
> **PR lifecycle:** Merge delivers the code. Record independent later work as Tasks and comments; complete the delivered outcome.
<!-- loopflow:task-pr-context:end -->

## What changes

- Chat keeps the same line at the same height, including inside an open checkout diff, when you hide a pane, switch Sessions, use **Open beside**, or switch Work from the sidebar, **⌘K**, or rapid **⌘[** / **⌘]** presses. If that row or snapshot is gone, Chat returns to the last message you saw. If you were following the latest reply, Chat keeps following it.
- Switching away in one window leaves the same Session in place in another window that shows it.
- The exact offset still lives only in memory for the current Desktop session. Quit and crash restore keep the saved reading place, draft, attachments, and steers as before.
- Pane zoom and hide, and Work switches, keep expanded rows, open diffs, and stashed drafts until you quit Desktop.

## User interface changes

- Commands: none added, removed, or renamed.
- Views: no new screens. Chat and TUI switching behaves as described above. `docs/surfaces.md` is updated to match.
- Task: none recorded.

## Model changes

No stored data changes. No Rust, SQL, or migration files are touched, so the stored-model counts stay at their base values. I did not run `scripts/model_size.py`.

In-memory `SessionChatModel` state changes:
- `restoringPlace` and `chatViewport` become one `pendingRestore: (place, viewport)?`.
- `saveChatViewport()` is removed. The viewport is now captured when the Chat host is dismantled, not when entering TUI.
- `TranscriptScroll.marker(for:)` becomes a `TranscriptScroll.Marker` view that takes the model.

## Risks and limits

- Capture happens on dismantle. If another window still shows the Session, the capture is skipped and that window stays where it is, so the restore depends on the other window's state.
- Zoom can reflow text. The same line stays selected, but its pixel offset can change.
- The covered cases are exercised in SwiftUI test hosts. Rapid **⌘[** / **⌘]** and **Open beside** in a real multi-window session have not been tried.

## Walkthrough

Scroll a long Chat up to a reply, press **⌘K** and pick another Work, then press **⌘[**. The same reply is back at the same height, not at the bottom. I did not run this in the app.

## After merge

- Rapidly switch Sessions in one pane while Chat is scrolled up, and confirm the same line returns.
- Watch for a jump to the bottom when a fresh transcript read arrives while a restore is pending.

## CI repair

The interrupted Chat restore test now mounts a tail-only page and delivers the saved passage after the intermediate mount leaves. This keeps the pending restore under test without relying on SwiftUI layout timing.
