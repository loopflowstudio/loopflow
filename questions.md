# Questions and assumptions

Nothing here is irreversible: the change is in-memory Desktop state with no storage or wire shape.

## Assumptions taken in concept review (2026-12-28, headless)

1. **The helper shrinks to what both callers share.** `RevisionFencedWrites<Key, Value>` drops the planned `Scope` parameter, `Token`, and coverage closures on every operation. Attendance's Machines move into its value. The rejected nouns are listed in the plan's Noun Inventory.
2. **`completedWork` is not pruned by readings.** The earlier plan cleared it when a newer list showed the Work open. That was new behavior and made one case worse (completed here, reopened elsewhere, completed elsewhere, Done off → `nil` instead of `true`). Today's `confirmedEnded` is never pruned, so this keeps current behavior.
3. **An answered attendance carries the Machine that answered**, replacing the owners captured at tap time. This is the one visible difference from today and only lasts until that Machine's next reading. Fallback if a test objects: keep tap-time owners and add the answering Machine as a separate field.

## Open, for whoever reviews the ship

- Should Desktop `Complete` go through `PendingChanges` as Mobile's does (plan d1)? It would make Complete optimistic on Desktop. The recorded direction paired attendance with `confirmedEnded` instead, so this work follows that.
- Should the open-only Work list say which Work ended (plan d2)? It would remove `completedWork` and the "completed elsewhere with Done off" limit from PR #2335.

## Implementation assumption

Only a sending entry needs a request ID. Carry it in the sending phase so a confirmed completion needs no synthetic ID.

## Compression assumption

A nil result from nonmutating `releasing(where:)` means no change. An empty result means the last write was released. This replaces the planned local copy and Boolean at each caller. Existing WorkStore and Review tests cover rollback and reading order.

## QA (headless, 2026-12-28)

No UI surface changed, so no screenshots apply. Repo-rule and architecture checks pass. Swift tests (`WorkStoreTests|WorkReviewTests|WorkDesktopNavigationTests`) could not run: this host has Swift 6.1.2 / macOS 15.5 and `Package.swift` needs 6.2 / macOS 26. They are unverified here; CI or a Swift 6.2 host must run them.
