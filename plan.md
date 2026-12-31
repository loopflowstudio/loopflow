# Name the Work in iPhone write failure Notices

Task `24bdcf`. Follow-up from `c3c5ce` (PR #2472, commit `958249203c`), ship-review finding f1, choice 1a. Flow: `mobile`.

## Outcome & demo

Every Work write failure and unconfirmed-write Notice on iPhone names the Work with `row.noticeName` (`shortName ?? identifier ?? title`) instead of `row.issue` (`identifier ?? "Work"`):

| Work | Before | After |
|---|---|---|
| has `shortName` `"sync"` | `LOO-2 couldn't be paused: …` or `Work couldn't be paused: …` | `sync couldn't be paused: …` |
| ticketed, no `shortName` | `LOO-2 couldn't be completed: …` | `LOO-2 couldn't be completed: …` (unchanged) |
| unticketed, no `shortName` | `Work couldn't be completed: …` | `Update the guide couldn't be completed: …` |

The unconfirmed form (`… may not have been completed. …`) updates identically because both flow through `Notice.write(subject, verb, …)` (`swift/Loopflow/Services/Notice.swift:43`). No copy in `Notice.write` changes.

### Demo & headless acceptance check

```bash
uv run python scripts/test_ios.py --screenshots \
  -only-testing:LoopflowiOSTests/WorkActionsTests \
  -only-testing:LoopflowiOSTests/WorkFeedTests
```

And per `DESIGN.md` after any `swift/` edit:

```bash
scripts/test_desktop.sh --filter 'DesignDisciplineTests|DesignRatchetTests'
```

## Passes

Built in `88ad0913eb`. All 31 selected iOS tests and 15 design checks passed. Inspected 12 Simulator PNGs across three themes. The short title needs two lines with its reason, and the 64-character title clips the verb. See `.lf/scratch/questions.md`.

## Visual Intent

- **Chrome budget.** No chrome added, folded, or removed. The existing `NoticePill` keeps its shape (`CornerRadius.row`) and position above the Work list; it grows to a second text line only when the sentence needs it, the height it already reaches with a `machine` diagnostic.
- **Hierarchy.** Unchanged. The Work list dominates in a one-second squint; a short Notice is still one line. The subject words at the start of the sentence change, and a title-length subject wraps instead of pushing the verb off the pill.
- **Surfaces and themes.** Reuses `NoticeView` / `NoticePill` / `NoticeCenter` as-is (`.surfaceElement` ground, `1 pt` `border`, `text` ink, neutral failure tone — no green, no new colors).
- **Visual verification.** Capture real iOS Simulator PNGs of the Work list with a failure Notice for unticketed Work (ordinary title `"Update the guide"` and ~60-char title) across `Loopflow Dark`, `Loopflow Light`, and `Terracotta`, and inspect every PNG directly before publishing.

## Review targets

All met at `813838847e` (concept review, built pass 1); none open.

- `notice-real-title-*.png` shows `couldn't be completed` in full in three themes.
- `notice-unticketed-*.png` keeps `There are open children.` whole on line two.
- `grep -rnE 'identifier \?\?|\.issue\b' swift/LoopflowiOS` leaves only `Copy Work ID` and the QR scanner; `noticeName` names the Work in every sentence.

## Deferred findings

For `ship-review`; none blocks this Task.

- **A 47-character title still hides the reason.** `notice-real-title-*` ends `couldn't be completed: There are o…`. Not a regression (`main` read `Work couldn't be completed: There are op…` on one line), but Work filed with `lf work create` is the ordinary case. Separate outcome: `.lineLimit(3)` on iPhone in `NoticePill` (one expression plus recapture); it also shows the verb for the 64-character title.
- **Compress-pass check coverage.** 17 iOS tests ran with one failure (`testInlineReconnectWaitsForFreshTasksAndPinsTheRefusingPeer`), fixed and re-run alone green; the other 16 were not re-run after the fix. `gate`/CI owns the suite.

- **Desktop and iPhone name the same sentence differently.** `Notice.write` is shared, but Desktop's subject is `Work.displayName` (`shortName ?? title`, `WorkTreeProjection.swift:589`) and iPhone's is `noticeName` (`shortName ?? identifier ?? title`). A ticketed Work with no short name fails as `Session input study couldn't be paused` on Desktop and `LOO-1 couldn't be paused` on iPhone. The iPhone rule survives on width alone. Separate outcome: one name rule in `swift/Loopflow/` if the two-line pill makes the identifier preference unnecessary (small; touches iPhone assertions that expect `LOO-n`).
- **The 64-character capture ends at `couldn't be comple…` in all three themes.** Consider verb-first copy in `Notice.write` (`Couldn't complete <name>: …`), which truncates the name instead of the verb. Separate outcome: shared with Desktop, ~30 assertions, infinitive forms for `taken off auto` / `left unattended`.
- **`TaskChildPolicy.question(issue:)`** takes a name, not an issue, on iPhone. Label rename only; shared with Desktop. Note.
