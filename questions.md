# Open questions — 24bdcf

## Does a long title push the verb out of the one-line pill?

`NoticePill` is one line on iPhone (`lineLimit(1)`, or `2` when a `machine`
diagnostic is attached), tail-truncated, and the subject leads `Notice.write`.
An unticketed Work with a long title and no `shortName` could render as
`Rewrite the pairing handshake so a second Ma…` with no verb and no reason.
Before this change the subject was an identifier or `"Work"`, so this never
came up on iPhone.

The plan captures this case deliberately (`notice-long-title-*.png` via
`HeldServer`'s existing `leadingRepository` parameter on `task(5)`) and does
not pre-emptively change `NoticePill` or `Notice.write`. If the capture shows
the verb lost, the options seen so far:

- verb-first copy in `Notice.write` (`Couldn't complete <name>: …`), matching
  `Completed <name>`; shared with Desktop, ~30 assertions, needs infinitive verbs
- middle-truncate or cap the subject only
- allow two lines for write failures on iPhone

Concept review chose the third for this Task (see assumptions). The first stays
open for the 64-character case; the `notice-long-title-*` capture decides
whether it becomes its own Task.

## Assumptions taken (reversible)

- Renamed `WorkFeed.change(issue:)` to `name:` and deleted `MobileWorkRow.issue`,
  since nothing in production reads it after the swap. The brief asked only for
  the swap at the sites; if a narrower diff is preferred, keep the label and
  property and change only the arguments.
- "8 sites" in the brief covers every `row.issue` site in the two files (6
  `row.issue` reads feeding 10 production `change(...)` calls: 2 in
  `WorkListView.swift` and 8 in `WorkPanelsView.swift`). All of them change;
  none is left on `row.issue`.
- Concept review reversed the earlier choice to leave the abandon dialog title
  alone: it now uses `current?.noticeName ?? work.title`. With `identifier ??
  title` a Work with a short name was asked about as `Abandon LOO-2?` and then
  failed as `sync couldn't be abandoned`. To undo, restore the one expression.
- Concept review made iPhone Notice text two lines (`lineLimit(2)` on iOS)
  rather than waiting for the capture to decide. Evidence: this Task is itself
  unticketed with no short name and a 46-character title, so the title-length
  subject is the ordinary case; at one line the pill would show the title and
  lose `couldn't be …`. Width figures are estimates until the
  `notice-real-title-*` captures exist. To undo, restore
  `notice.machine == nil ? 1 : 2`; the brief's swap stands either way, but then
  the verb question below is live for most Work filed with `lf work create`.
