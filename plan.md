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

Expected:
1. New test in `swift/LoopflowiOSTests/WorkActionsTests.swift` refuses `feed.complete(row)` on unticketed `HeldServer.task(7)` (`"Update the guide"`) with a plain sentence (no `machine` diagnostic, forcing the tight 1-line `NoticePill`) and asserts `feed.notices.event?.text == "Update the guide couldn't be completed: There are open children."` (fails on `main` with `"Work couldn't be completed: …"`).
2. Both iOS test classes and Desktop design checks pass.
3. Rendered Simulator PNGs land in `.lf/scratch/screenshots/`:
   - `notice-unticketed-Loopflow Dark.png`, `notice-unticketed-Loopflow Light.png`, `notice-unticketed-Terracotta.png`
   - `notice-long-title-Loopflow Dark.png`, `notice-long-title-Loopflow Light.png`, `notice-long-title-Terracotta.png`
   - `notice-real-title-Loopflow Dark.png`, `notice-real-title-Loopflow Light.png`, `notice-real-title-Terracotta.png`
4. **Gate, not a note:** in every `notice-real-title-*` PNG the words `couldn't be completed` are fully visible on a 390 pt screen. The fixture title is this Task's own, `"Use noticeName for iPhone write failure Notices"` (46 characters, `tracker: null`, `short_name: null` in `lf work show 24bdcf --json`) — the ordinary shape of Work filed with `lf work create`, not an edge case.
5. Inspect every PNG directly and record what the pill shows for the 64-character `notice-long-title-*` case in `.lf/scratch/questions.md`.

## Noun inventory

| Noun | Disposition | Reason / replacement |
|---|---|---|
| `MobileWorkRow.issue` (`swift/LoopflowiOS/WorkListView.swift:282`) | **deleted** | Replaced by `MobileWorkRow.noticeName`; drops the `"Work"` fallback. Zero remaining production callers. |
| `WorkFeed.change(_:issue:verb:show:)` (`issue:` label) | **collapsed** | Renamed to `WorkFeed.change(_:name:verb:show:)` so the parameter matches `noticeName` and `PendingChanges.make(subject:)`. Keeps `String` (not `MobileWorkRow`) because `complete` captures the name before row mutation and tests pass string literals. |
| `MobileWorkRow.noticeName` (`swift/LoopflowiOS/WorkListView.swift:283`) | **survives** | Canonical compact Work label for iPhone Notices and dialogs: `shortName ?? identifier ?? title`. Prefers `identifier` over `title` unlike `displayName` so ticketed Work stays compact (~5–8 chars) in a one-line Notice pill. |
| `MobileWorkRow.displayName` (`swift/LoopflowMobile/MobileWorkList.swift:61`) | **survives** | `shortName ?? title` for list headings, scoped titles, and review parents where identifiers are shown separately or full titles fit. |
| `Notice.write(_:_:unconfirmed:failure:key:action:)` (`swift/Loopflow/Services/Notice.swift:43`) | **survives** | Shared Desktop/iPhone failure and unconfirmed-write sentence builder. Unchanged. |
| inline `current?.identifier ?? work.title` (`swift/LoopflowiOS/WorkPanelsView.swift:162`) | **collapsed** | Becomes `current?.noticeName ?? work.title`. It was a fourth name rule (skips `shortName`): the dialog asked `Abandon LOO-2?` and its failure Notice would then say `sync couldn't be abandoned`. The complete flow already asks, confirms and fails under one name. |
| `NoticePill` text `lineLimit(notice.machine == nil ? 1 : 2)` (`swift/Loopflow/Services/Notice.swift:186`) | **collapsed on iPhone** | `lineLimit(2)` under `#if os(iOS)`; macOS keeps the existing rule. The two-line pill already exists for diagnostics; a title-length subject needs the same room. |
| `TaskChildPolicy.question(issue:openChildren:)` (`swift/LoopflowiOS/MobileDeckView.swift:116`) | **survives** | Shared with Desktop; iPhone already passes `$0.noticeName`. Leave parameter label untouched. |

No storage, wire DTO, or migration nouns change.

## Source of truth & affected surfaces

- **Source of truth:** `MobileWorkRow.noticeName` (`shortName ?? identifier ?? title`, where `MobileWorkRow.init` already normalizes empty `shortName` to `nil`). When a Work has neither `shortName` nor `identifier`, `title` is always present on `MobileWorkRow`.
- **Pipeline:** `WorkFeed.change(_:name:verb:show:)` (`swift/LoopflowiOS/WorkListView.swift:161`) forwards `name` as `subject:` to `PendingChanges.make` (`swift/Loopflow/Services/PendingChanges.swift:89`), which posts `Notice.write(subject, verb, unconfirmed:, failure:, key:, action:)` on refusal or unconfirmed outcome.
- **All iPhone production sites (6 `row.issue` reads feeding 10 `change` calls):**
  - `swift/LoopflowiOS/WorkListView.swift`
    - `:152` `WorkFeed.complete`: replace `let issue = row.issue` with `let name = row.noticeName` and reuse `name` for `"Completed \(name)"` (`:156`), Undo/Reopen `.workReopen` (`:154`), and `.workComplete` (`:157`).
    - `:161` `WorkFeed.change(_:name:verb:show:)`: rename `issue:` to `name:` and pass `subject: name`.
    - `:282` `extension MobileWorkRow`: delete `var issue: String { identifier ?? "Work" }`.
  - `swift/LoopflowiOS/WorkPanelsView.swift`
    - `:162` abandon confirmation title: `current?.identifier ?? work.title` → `current?.noticeName ?? work.title`, so the question and its failure Notice name the Work the same way.
    - `:165` abandon confirmation action: `row.issue` → `row.noticeName` (`name:`).
    - `:318` `run(_:from:)`: `row.issue` → `row.noticeName` (`name:`).
    - `:324` `pause(_:stop:)`: `row.issue` → `row.noticeName` (`name:`).
    - `:350` `workMetadata(_:)`: `let issue = row.issue` → `let name = row.noticeName`, feeding `.workReopen` (`:355`), `.workUnassign` (`:368`), and `.workClaim` (`:372`).
    - `:398` `runItems(_:pending:)`: `let issue = row.issue` → `let name = row.noticeName`, feeding `.workAuto` (`:414`) and `.workAttend` (`:420`).
- **Existing iPhone tests updated for the renamed label / deleted property:**
  - `swift/LoopflowiOSTests/WorkFeedTests.swift`: `:997` and `:1004` (`issue: row.issue` → `name: row.noticeName`); `:1020` and `:1188` (`issue:` → `name:`).
- **Sibling surfaces audited (intentionally unchanged):**
  - **Desktop** (`swift/LoopflowMac/Work/WorkStore.swift:327`): `triageFailure` calls `Notice.write(projection.title(for: .work(work)), …)`, where `title(for:)` resolves `work(id)?.displayName ?? id.rawValue`. Desktop already names unticketed Work and has wide window width for titles.
  - **iPhone completion success & children prompt:** `WorkListView.swift:156` (`"Completed \(row.noticeName)"`) and `MobileDeckView.swift:116` (`TaskChildPolicy.question(issue: $0.noticeName, …)`) already use `noticeName`.
  - **iPhone review open error** (`MobileReviewView.swift:215`): `"Work couldn’t be opened"` is a read error when opening a `WorkId` before a row exists; no `MobileWorkRow` is in hand.

## Boundaries & security

- **390 pt one-line truncation boundary:** `NoticePill` (`swift/Loopflow/Services/Notice.swift:186`) renders `Text(notice.text)` with `.lineLimit(notice.machine == nil ? 1 : 2)` and default tail truncation. Because the subject leads `Notice.write`, an unticketed Work with no `shortName` and a long title (~60 chars) can push the verb and refusal reason past the trailing ellipsis on a 390 pt iPhone screen.
  - **This is the ordinary case, not a boundary.** Work filed with `lf work create` has no tracker identifier and no `shortName`; this Task is one (46-character title). `title + " couldn't be completed"` is 68 characters against roughly 40–45 that fit one line at 390 pt (estimate, to be confirmed by the capture), so with a one-line pill the swap would replace `Work couldn't be completed: There are …` (what happened, not which Work) with `Use noticeName for iPhone write failure Not…` (which Work, not what happened) — right after a `Completed <same title>` pill.
  - So the pill gets two lines for every Notice on iPhone: `.lineLimit(2)` under `#if os(iOS)`, the existing `machine == nil ? 1 : 2` rule on macOS. Short Notices still render on one line. This plan does **not** truncate `noticeName` or reword `Notice.write` (shared with Desktop and ~30 assertions).
  - `notice-real-title-<theme>.png` (46 characters, `leadingRepository` titles `[0]`) is the gate. We also capture `notice-long-title-<theme>.png` on purpose using `HeldServer(machineID: …, leadingRepository: (name: "loopflow", titles: ["Rewrite the pairing handshake so a second Mac reconnects cleanly"]))` — `HeldServer` already constructs unticketed `HeldServer.task(5)` with `identifier: nil` and `shortName: nil`, requiring zero fixture code changes. Inspecting the PNG provides direct evidence for whether a follow-up is warranted.
- **Test synchronization detail:** `feed.complete(row)` posts `"Completed \(name)"` synchronously before the async refusal arrives. For a refusal with `machine: nil`, wait on `feed.notices.event?.text.contains("couldn't be") == true` (not `feed.notices.event != nil` or `machine != nil`).
- **Security & privacy:** No `lf security-review` needed. No auth, credentials, network payloads, storage, or untrusted input paths change; `noticeName` only selects among strings already rendered on screen.

## Visual Intent

- **Chrome budget.** No chrome added, folded, or removed. The existing `NoticePill` keeps its shape (`CornerRadius.row`) and position above the Work list; it grows to a second text line only when the sentence needs it, the height it already reaches with a `machine` diagnostic.
- **Hierarchy.** Unchanged. The Work list dominates in a one-second squint; a short Notice is still one line. The subject words at the start of the sentence change, and a title-length subject wraps instead of pushing the verb off the pill.
- **Surfaces and themes.** Reuses `NoticeView` / `NoticePill` / `NoticeCenter` as-is (`.surfaceElement` ground, `1 pt` `border`, `text` ink, neutral failure tone — no green, no new colors).
- **Visual verification.** Capture real iOS Simulator PNGs of the Work list with a one-line failure Notice for unticketed Work (ordinary title `"Update the guide"` and ~60-char title) across `Loopflow Dark`, `Loopflow Light`, and `Terracotta`, and inspect every PNG directly before publishing.

## What goes

### Deleted in this change
- The inline `identifier ?? title` name rule in the abandon dialog title, and the one-line limit on iPhone Notice text.
- `MobileWorkRow.issue` (`swift/LoopflowiOS/WorkListView.swift:282`) and its `"Work"` fallback.
- The `issue:` argument label on `WorkFeed.change`.

### Exclusions (not in this Task)
- Rewording `Notice.write` to verb-first copy (`"Couldn't complete <name>: …"`).
- Subject truncation, and any `NoticePill` change on macOS.
- Desktop (`swift/LoopflowMac/`), which already names Work in write failures.
- `TaskChildPolicy.question(issue:openChildren:)` label (shared with Desktop).

## Passes

Single end-to-end pass (indivisible change, <100 lines):

1. **Swap all iPhone write-failure Notice sites and remove `MobileWorkRow.issue`:**
   - Update `swift/LoopflowiOS/WorkListView.swift` (`complete`, `change(_:name:verb:show:)`, delete `MobileWorkRow.issue`).
   - Update all 5 `row.issue` blocks (8 `feed.change` calls) in `swift/LoopflowiOS/WorkPanelsView.swift`.
   - Update the 4 `feed.change` calls in `swift/LoopflowiOSTests/WorkFeedTests.swift` (`:997`, `:1004`, `:1020`, `:1188`).
   - `swift/Loopflow/Services/Notice.swift:186`: `.lineLimit(2)` on iOS, existing rule on macOS; abandon dialog title at `WorkPanelsView.swift:162` uses `noticeName`.
2. **Add regression test and three-theme Simulator captures in `swift/LoopflowiOSTests/WorkActionsTests.swift`:**
   - Add an unticketed refusal test using `HeldServer.showLocalAndRemoteAgents()` (`HeldServer.task(7)`, `"Update the guide"`) with `server.refuse("There are open children.")` (`machine: nil`), calling `feed.complete(row)`, asserting `feed.notices.event?.text == "Update the guide couldn't be completed: There are open children."`, and capturing `notice-unticketed-\(theme.name)` in Dark, Light, and Terracotta.
   - Add title-length captures using `HeldServer(machineID: …, leadingRepository: (name: "loopflow", titles: ["Use noticeName for iPhone write failure Notices", "Rewrite the pairing handshake so a second Mac reconnects cleanly"]))` (`HeldServer.task(5)` → `notice-real-title-\(theme.name)`, `HeldServer.task(6)` → `notice-long-title-\(theme.name)`), refusing `feed.complete(row)` with `"There are open children."`, asserting the exact `Notice` text, and capturing each in Dark, Light, and Terracotta.
3. **Verify & inspect:**
   - Run `uv run python scripts/test_ios.py --screenshots -only-testing:LoopflowiOSTests/WorkActionsTests -only-testing:LoopflowiOSTests/WorkFeedTests`.
   - Run `scripts/test_desktop.sh --filter 'DesignDisciplineTests|DesignRatchetTests'`.
   - Open and inspect all 9 PNGs in `.lf/scratch/screenshots/`. `couldn't be completed` must be fully visible in all three `notice-real-title-*`; record what the 64-character case shows in `.lf/scratch/questions.md`.

## Review targets

- `notice-real-title-*.png` (46-character unticketed title, 390 pt, three themes) shows `couldn't be completed` in full.
- `notice-unticketed-*.png` (`Update the guide`) is still a one-line pill.
- No iPhone production code reads `identifier ?? "Work"` or `identifier ?? work.title` to name a Work; `noticeName` is the only rule in `swift/LoopflowiOS/`.

## Deferred findings

For `ship-review`; none blocks this Task.

- **Desktop and iPhone name the same sentence differently.** `Notice.write` is shared, but Desktop's subject is `Work.displayName` (`shortName ?? title`, `WorkTreeProjection.swift:589`) and iPhone's is `noticeName` (`shortName ?? identifier ?? title`). A ticketed Work with no short name fails as `Session input study couldn't be paused` on Desktop and `LOO-1 couldn't be paused` on iPhone. The iPhone rule survives on width alone. Separate outcome: one name rule in `swift/Loopflow/` if the two-line pill makes the identifier preference unnecessary (small; touches iPhone assertions that expect `LOO-n`).
- **If the 64-character capture still loses the verb at two lines**, the remaining fix is verb-first copy in `Notice.write` (`Couldn't complete <name>: …`), which truncates the name instead of the verb. Separate outcome: shared with Desktop, ~30 assertions, infinitive forms for `taken off auto` / `left unattended`.
- **`TaskChildPolicy.question(issue:)`** takes a name, not an issue, on iPhone. Label rename only; shared with Desktop. Note.
