# LOO-1087 open questions & headless assumptions

1. **Delete dead vocabulary vs. close as already fixed?**
   `ProgramStatusState.done.label` became `"Finished"` in `#2025` and no production screen prints it on a Task row. Assumption: delete the dead program-status display vocabulary (`label`, `summaryOrder`, `summary`, `displayText`, `workTone`, `StatusMark(status:)`, `TaskRowStatus.{program,lifecycle,unread}`, `TaskState`), because `"Finished"` still collides with Rust's `Finished; complete the Task` sentence and leaving dead status constructors invites regression.

2. **"Waiting in terminal" banner sentence.**
   Today: `Blocked · Question · <msg>` (or `"Blocked"` if no details). Assumption: drop the leading `"Blocked · "` prefix (the banner title `"Waiting in terminal"` already says it) and fall back to `"Open the terminal to respond."` when a blocked report carries no `kind`, `progress`, or visible `msg`, so bare OSC 7501 `state=blocked` reports still display the banner without keeping `ProgramStatusState.label`.

3. **`WorkTone.running` / `.done` and `SessionOverviewGridView`.**
   Neither tone has any production producer; `SessionOverviewGridView.glyph(_:)` only had dead switch arms for them because `MobileTaskRow.status` only ever emits `.warning`, `.failure`, or `nil`. Assumption: delete both cases and remove the two dead switch arms (keeping `palette.working`, `palette.workingTone`, `palette.success`, and `palette.successTone` intact for theme previews, diffs, and `ProofOfWorkStrip`).

4. **`ThemeCard` swatch labels (`ThemeChooser.swift:190`).**
   Currently shows `"Busy" / "Blocked" / "Error"`. Assumption: update to `"Working" / "Waiting" / "Failed"` to match `DESIGN.md` Run status wording and eliminate the last `"Busy"` literal in production Swift.

5. **Rust `SelectionState::{Available, Busy}`.**
   Left untouched here; tracked under parent `LOO-1149` if Session-axis filtering is retired later.

6. **`SessionRecord.statusLabel` / `SessionAvailability.label` (added by concept review).**
   The first draft excluded `SessionAvailability.label` as "still read". Its only reader is `statusLabel`, whose only caller is one test assertion. Assumption: delete both here, since `"Available"` is the same kind of dead status word.

7. **Bare blocked sentence vs. no sentence.**
   Kept question 2's fallback sentence rather than a sentence-less banner; reversible, listed under `## Deferred findings` in `plan.md`.


8. The offscreen catalog contains Work windows. The shared TaskRow fixture lives in mobile-task-rows, and desktop-chat had no prompt. Added a terminal-prompt viewport to exercise the actual permission banner across themes. Whitespace-only messages use the same response hint as empty prompts after filtering.

9. Compress pass. The design plan retained StatusMark, but the adapter removal leaves it with no consumers outside WorkPaletteTests. Remove the unused phrase view and isQuiet, preserve StatusDot, and check the actual TaskRow under focus. Only Mobile draws TaskRow now. Drop unused Desktop row options and keep the opening action for refused creations. All unread rows provide one explanation.
10. Expose only the latest blocked prompt on the snapshot. Read raw records in transport tests so the wire checks do not depend on display filtering.

11. CI repair assumes the simulated reader-floor bump raced the old fixture server. Stop that server before raising the floor and gate the resumer on the replacement server being ready.
