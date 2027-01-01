# Questions and assumptions (headless design, dad2c0)

## Open

1. **How is the Desktop dialog itself shown in screenshots?** The offscreen
   harness renders Loopflow views, not system alerts, and a system dialog
   follows only light/dark appearance, not the Loopflow theme. The plan
   verifies the themed pane state in three themes and captures the Mobile
   dialog in Simulator. If the direction means a themed, in-window dialog
   rendered by `LoopflowDesign`, that is a new primitive and a bigger Task.
   Assumed: system `confirmationDialog`, matching "Use terminal here?" on
   Mobile and "Replace the text in this composer?" in the shared composer.

2. **"Align Session row action copy" has no app surface today.** No Swift
   view renders `SessionAction`; only `lf session ls` and `--explain` print
   it. Assumed it means: the control in both apps is labelled from the same
   words ("Take over"), and the row help states the same cost sentence the
   dialog shows. If it means rendering the action on Session rows in the
   sidebar or switcher, that is not designed here.

## Assumptions taken (reversible)

3. **Consent travels as `session.open(take_over: true)` from the app, not as
   `--take-over` on Desktop's pane command.** Rejected the flag because the
   pane command is cached per address, and the remote path (`lf open
   --here`) would need a new CLI flag that #2531 chose not to add. Cost: the
   request needs the pane's grid and must run without the read deadline.

4. **The cost sentence lives in Rust and rides the refusal** (`data.cost`,
   and `take_over` on Desktop's status reading) rather than being a Swift
   constant. Dialog title and button labels are Swift, once, shared by both
   apps. Switching to Swift-only copy later is a deletion.

5. **The refusal is the only trigger.** The row's `state`/`action` never
   pre-empts the open with a dialog, since it can be stale and selecting a
   Session should not raise a modal.

6. **Mobile keeps its "saved, but not running → Start it" first step** for
   these Sessions. Listed as a follow-up; fixing it needs `session.attach`
   to distinguish a live unshared client.

7. **Status reading gains a required key without a revision of its own.**
   It has none; Desktop and the `lf` it launches already must match under
   protocol 76. One line added to the existing unreleased note.
