# 24bdcf — Simulator findings

Inspected all 12 PNGs in `.lf/scratch/screenshots/` at 390 pt. Loopflow Dark,
Loopflow Light and Terracotta showed the same line breaks.

- `notice-unticketed-*` shows “Update the guide couldn't be completed:” on
  line one and “There are open children.” on line two. The one-line estimate
  missed the length of the reason. Keep both lines so the reason stays intact.
- `notice-real-title-*` shows the whole title and verb. Line two reads
  “Notices couldn't be completed: There are o…”. The exact Task title has
  47 characters including spaces.
- `notice-long-title-*` reads “Rewrite the pairing handshake so a second” then
  “Mac reconnects cleanly couldn't be comple…”. The verb is clipped and the
  reason is hidden. For ship-review, consider putting the verb first as a
  separate change to shared `Notice.write` copy.
- `notice-diagnostic-*` keeps the LOO-2 guidance and the database diagnostic
  visible in full. The completion captures use `feed.complete(row)`, without
  the swipe action's Show button.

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
- iOS allows up to two lines for all Notices. macOS retains its previous rule.
- The capture test gives each title its own `leadingRepository` with the same
  first unticketed row, `HeldServer.task(5)`. This keeps the list and Machine
  setup constant across all three lengths and avoids mixing the two fixture
  builders that both allocate task 6. Spaces in theme names become
  hyphens during export in `scripts/test_ios.py`.
