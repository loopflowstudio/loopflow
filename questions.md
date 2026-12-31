# Open questions — 723ceb

Assumptions taken headless; each is reversible before publish.

1. **Sentence lives in Swift, not on the wire.** The brief specifies
   `{ label, cleaned }` (matching the existing `AbandonOutcome` struct), and
   Desktop aggregates batch abandons into a count sentence while CLI prints a
   different line (`"checkout and branches retained"` plus stderr diagnostic).
   Authoring `WorkEnding.retained(_:)` once in `Loopflow` (`WorkScopes.swift`,
   beside `WorkEnding.consequence`) shares it across Desktop and Mobile without
   a new Rust field. Alternative: `retained: String?` on the wire like
   `TaskCompleted.pending`. Took the brief's shape.

2. **Strict unknown-field rejection on both sides.** `AbandonOutcome` adds
   `#[serde(deny_unknown_fields)]` and Swift `AbandonOutcome` uses
   `decoder.contractFields(CodingKeys.self)`, matching `WorkAttendance` and
   `WorkList`.

3. **No cleanup reason in the Notice.** Cleanup errors are CLI-worded
   (`"use --force to discard them"`) and stay in the request journal. Surfacing
   the cause in apps requires rewording blockers separately. Left out.

4. **Wording says "may remain".** `finish_abandon` can stop after removing the
   checkout but before deleting the branch, so `cleaned: false` means cleanup
   did not finish rather than that all three resources survive.

5. **Children are not covered.** `settle_children` runs `finish_abandon` on
   abandoned descendants and logs failures only to the journal; `cleaned`
   describes the named Work alone. Reporting retained children stays out of
   scope.

6. **Desktop batch with both a failed row and a retained row.** `NoticeCenter`
   holds one `.event` at a time. Posting `WorkEnding.retained` unconditionally
   after the loop ensures a retained Work that just vanished from the open list
   is never silent; failed rows remain visibly open and selected in the sidebar.

7. **Notice action on Desktop vs. Mobile.** Transient `.event` with no Retry
   action (Retry would require allowing abandon on ended Work in the apps). On
   Mobile, `received:` forwards `question.show` (`nil` when invoked from
   `WorkPanelsView`'s `···` menu, `"Show"` when a list caller passes `show:`).

8. **`cleaned` is read from the retirement row (concept-review).** `finish_abandon`
   returns `Ok` and keeps the checkout when the PR already merged, so
   `cleanup.is_ok()` alone would report `cleaned: true`. Took `is_ok()` and no
   unretired `task_retirements` row. This also changes the CLI line for that
   case from `PRs and branches removed` to the retained line. Alternative:
   leave `is_ok()` and accept silence there.

9. **One name, `AbandonOutcome` (concept-review).** The Swift mirror and the
   fixture (`tests/fixtures/dto/abandon_outcome.json`) take the Rust name
   instead of `WorkAbandoned` / `work_abandoned.json`.


10. **Use retirement evidence under the lock.** Instead of rereading the row
    after releasing the lock as in #8, share the sweep's decision inside
    `cleanup_abandoned`. It has the reconciled intent and the result of
    `retire_missing_checkout`. No pending intent needs no release. This avoids
    a racing read and keeps the sweep diagnostic for a merged PR.
