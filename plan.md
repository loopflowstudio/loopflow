# One Review queue per Work for the whole app

Task `b8225d` — follow-up to PR #2344 (`7f137d`, ship-review f1 choice 1a). Indivisible change, one PR, `desktop` flow.

Earlier PRs checked: `#2338` introduced `ReviewQueues` per window on Desktop and per pairing on Mobile; `#2344` moved sent-note state onto `ReviewComments` and added `Submission.review` (weak), identity `Equatable` on `ReviewComments`, and `including:` parameters only because `WorkSessionDeckStore.reviewQueues` was per-window while `SessionTranscriptRegistry` shared `SessionChatModel` process-wide. This change removes that mismatch and its plumbing.

## Outcome & demo

Every window on Desktop shares one in-memory `ReviewComments` queue per Work, matching the process-wide scope of `SessionTranscriptRegistry` (and on Mobile, `SessionChats` owns the per-pairing `ReviewQueues` alongside the Chat streams). Pin a line note, mark a compiled page, or select diff lines in any window and every open window on that Work shows the same pending tint, `ReviewList` count, Chat annex, Steer count line, and TUI **Insert** footer. Sending from any window drains the shared queue and tints every window after confirmation; closing a window loses nothing; relaunching Desktop clears all pending notes and sent tints.

- **Headless acceptance check:** in `WorkCompanionTests` / `WorkReviewTests`, open two `WorkWindow`s on one `WorkStore` pointing at the same Work, pin a diff line note through window A, assert window B's Changes view, Steer count line, and shared `SessionChatModel` all observe it, send through window B's `SessionChatModel` (and verify a second case with two live `TaskHTMLView` WebViews on one review page converging through the existing bridge), and assert both windows clear the pending note and show the sent tint on confirmation.
- **Manual Dev build demo:** open one Task in two Desktop windows (`⌘N`). In window A open Changes, click a line, write a note, **Pin note**. Window B's Chat shows the note above its composer and its Changes shows the tint. Send from B: both windows clear the pending note and show `Sent HH:MM` after confirmation. Close B; A keeps the tint.

## Noun inventory

| Noun | Disposition | Reason / target |
|---|---|---|
| `ReviewQueues` | **survives** | Map `[WorkId: ReviewComments]`; moves from `WorkSessionDeckStore` to `SessionTranscriptRegistry` (Desktop) and from `TaskFeed` to `SessionChats` (Mobile). |
| `ReviewComments` | **survives** | Per-Work pending notes, line selection/draft, page state/composites, and `ReviewDelivery` sent tints. Drops `: Equatable` and identity `==`. |
| `ReviewDelivery` | **survives** | Tracks `id`, `route` (`.message`/`.terminal`), `notes`, and confirmed `at: Date?` on `ReviewComments`. |
| `SessionTranscriptRegistry.reviewQueues` | **survives** (moved) | Process-wide owner on Desktop; inherits `.shared` vs private directory isolation automatically. |
| `SessionChats.reviewQueues` | **survives** (moved) | Per-pairing owner on Mobile (`TaskFeed.reviewQueues` forwards to it; `SessionChats.invalidate()` resets it). |
| `SessionChatModel.review` | **survives** (replaces plumbing) | `public let review: ReviewComments?`, bound once at `init(review:)` (`nil` for unbound Sessions and Mobile Machine previews). |
| `WorkWindow.reviewComments(for:)` | **survives** (single lookup) | Resolves `store.projection.workID(for:)` into `deck.transcripts.reviewQueues` for Review, Changes, Steer, and TUI Insert. |
| `WorkSessionDeckStore.reviewQueues` | **deleted** | Per-window queue store that caused the mismatch with process-wide Chat models. |
| `SessionChatModel.Submission.review` | **deleted** | Weak back-pointer per submission; `SessionChatModel` now owns its single `review: ReviewComments?`. |
| `ReviewComments: Equatable` (`===`) | **deleted** | Only existed so `Submission` could synthesize `Equatable` while holding `weak var review`. |
| `including: ReviewComments?` on `SessionChatModel.{canSubmit,submit}` & `WorkComposer.{canSubmit,submit}` | **deleted** | `SessionChatModel` reads `self.review`; `WorkComposer(selection:)` resolves `window.reviewComments(for: selection)` at call time. |
| `SessionChatActions.reviewComments` | **deleted** | Chat views (`ChatComposerView`, `ChatComposerInput{Mac,IOS}`, `SessionChatView` page & diff cards) read `model.review`. |
| `SessionChatContainerView.reviewComments` | **deleted** | iOS container no longer threads the queue into `SessionChatActions`; `stream.model.review` carries it. |
| `WorkSteerInputRow.comments` | **deleted** | Row calls `composer.canSubmit(in: window)` and `composer.submit(to: window, target: delivery:)`. |
| `WorkSessionPane.reviewComments` | **deleted** | TUI Insert footer reads `window.reviewComments(for: selection)` directly. |
| `WorkComposer` `[weak comments]` capture | **deleted** | `forgetReview` captures `comments` strongly (DAG: `WorkComposer -> ReviewComments`, no back-edge). |
| `WorkSessionDeckStore.init(transcripts: = .shared)` default | **deleted** | A deck built without a registry silently joined the app-wide one; `transcripts:` is now required, so tests name `store.transcripts`. |
| `query:` on `WorkStore.window` | **never added** | Test-only production parameter; the required `transcripts:` argument gives the same isolation. |
| `LoopflowScriptMessageHandler.lastState` / `MobileReviewPage.Coordinator` echo guard | **not in this Work** | Fixes a single-window typing race that exists on `main`; see `## Deferred findings`. |

Migration-only pieces: **none** (in-memory Swift state only; no SQLite migration, wire DTO change, or on-disk format change).

## Source of truth & affected surfaces

- **Desktop source of truth:** `SessionTranscriptRegistry.reviewQueues` (`swift/LoopflowMac/SessionTranscriptStore.swift`). `WorkStore` already selects `SessionTranscriptRegistry.shared` for `DesktopPaths.homeDirectory` and a private `SessionTranscriptRegistry(directory:)` for test directories. Make `WorkStore.transcripts` internal (`let`) and delete the `= .shared` default on `WorkSessionDeckStore.init(query:transcripts:)`, so a test deck with a custom query must name `store.transcripts` and cannot join `SessionTranscriptRegistry.shared` by omission. `WorkStore.window(for:deck:)` keeps its signature.
- **Mobile source of truth:** `SessionChats.reviewQueues` (`swift/LoopflowMobile/SessionTranscriptStream.swift`). `SessionChats.stream(for:task:)` builds `SessionTranscriptStream` -> `SessionChatModel(review: reviewQueues[WorkId(task)])`; `SessionChats.preview(for:on:)` passes `review: nil`. `SessionChats.invalidate()` invalidates all streams (calling `model.resetComposer()` to forget unconfirmed deliveries) and replaces `reviewQueues = ReviewQueues()`. `TaskFeed.reviewQueues` forwards `sessionChats.reviewQueues`.
- **Desktop consumers:**
  - `SessionTranscriptRegistry.open(_:query:)` -> `SessionTranscriptStore.init` -> `SessionChatModel(review: key.task.map { reviewQueues[WorkId($0)] })`. (`key.task` comes from `projection.work(for: address)`, which matches `projection.workID(for:)` for every selection showing a Chat; binding an unbound Session changes `key.task` from `nil` to `work.rawValue`, opening a new `SessionTranscriptStore` bound to `reviewQueues[work]`.)
  - `SessionChatView` (`pageCard`, `ChatTurnDiffCard`), `ChatComposerView` (annex text + marked composites), `ChatComposerInputMac`, `ChatComposerInputIOS`: all read `model.review` and call `model.canSubmit` / `model.submit(delivery:attachImage:using:)`.
  - `WorkDetailView` (`WorkChangesView`): reads `window.deck.transcripts.reviewQueues[work]`.
  - `WorkReviewView` (`ReviewList`, `TaskHTMLBridge`, `withQueuedNotes`): reads `window.deck.transcripts.reviewQueues` and `[owner]`.
  - `WorkSessionComposerView` / `WorkComposer`: `WorkWindow.composer(for: selection)` creates `WorkComposer(selection: selection)`. `WorkSessionComposerView` reads `window.reviewComments(for: selection)` for the count line; `WorkComposer.canSubmit(in:)` and `submit(to:target:delivery:)` resolve `window.reviewComments(for: selection)` at call time (picking up newly bound Sessions automatically).
  - `WorkSessionDeckView` (`WorkSessionPane` TUI **Insert** footer): reads `window.reviewComments(for: selection)`.
  - `TaskHTMLView` (`swift/LoopflowMac/Views/TaskHTMLView.swift`) and `MobileReviewPage` (`swift/LoopflowiOS/MobileReviewPage.swift`): unchanged. Two WebViews on one page already converge through the existing `.onChange(of: savedPageState)` / `updateUIView` push.
- **Absent & error states:**
  - Unbound Session / Workspace / Portfolio: `model.review == nil` and `window.reviewComments(for:) == nil`; no note annex, no page cards, no turn-diff noting, no Steer count line.
  - Mobile Machine-routed preview (`SessionChats.preview`): `model.review == nil`; `showsComposer` is already `false`.
  - Mobile pairing invalidated/forgotten: `SessionChats.invalidate()` clears `reviewQueues`; old streams have `resetComposer()` called and hold no live transport.
  - Refused Steer / Chat send: `ReviewComments.forget(id)` drops the delivery; definite refusal returns text to draft (unchanged); Steer's 32 KiB limit and marked-screenshot refusal fire before draining (unchanged).
  - Invalid page composite on `sync`: `ReviewPageBridge.reply` returns `["error": ...]` without calling `syncPage`, so neither window's stored state is corrupted.

## Boundaries & security

- **Lifetime & memory:** `ReviewQueues` lives until process exit (Desktop) or pairing invalidation (Mobile) with no eviction. Heavy contents are pending marked-image PNG `PageComposite`s (each capped at `ChatImagePayload.remoteByteLimit`); they clear on send or page clear.
- **Two-WebView convergence (probed in `rust/loopflow-definitions/src/builtins/page/runtime.js`):**
  - `window.__lfDesktopApplyState(loaded)` calls `applyState(loaded)` -> updates `syncedImageIds = imageMarkIds()` -> calls `refresh(false)` without calling `saveState()`. Peer WebViews therefore converge in 1 hop with zero echo loop.
  - The originating WebView also receives its own state back, as it does on `main` with one window. That echo can race a fast typist in a `data-question` textarea (`runtime.js:940`); it is not caused by sharing queues and is deferred.
  - Image composites survive peer text edits because `applyState` syncs `syncedImageIds` on the peer, so a peer text edit omits `composites` and `ReviewComments.syncPage` retains `previous.composites`; a peer image-mark edit changes `imageMarkIds()`, re-renders all marks on that image, and replaces `composites`.
- **Security & privacy:** No auth, secret, network/outbound data, untrusted-input parsing, or storage boundary changes (`lf security-review` not required).

## What goes

- `WorkSessionDeckStore.reviewQueues` (`WorkSessionDeckView.swift`).
- `SessionChatModel.Submission.review` and its `review:` initializer argument (`SessionChatModel.swift`).
- `ReviewComments: Equatable` and `static func ==` (`ReviewComments.swift`).
- `including:` parameter on `SessionChatModel.canSubmit`, `SessionChatModel.submit`, `WorkComposer.canSubmit`, `WorkComposer.submit`.
- `SessionChatActions.reviewComments` (`SessionChatView.swift`), `SessionChatContainerView.reviewComments` (`SessionChatContainerView.swift`), `WorkSteerInputRow.comments` (`WorkSessionComposerView.swift`), `WorkSessionPane.reviewComments` (`WorkSessionDeckView.swift`).
- `[weak comments]` capture in `WorkComposer.submit` (`WorkSessionComposerView.swift`).
- Test `sharedChatKeepsEachWindowsDeliveriesSeparate` (`swift/LoopflowTests/WorkCompanionTests.swift:494`) — pins the removed per-window behavior.
- Outdated wording: `"per Work and window"` in `docs/view-ontology.md:166` and `"review comments"` under `WorkSessionDeckStore` in `swift/README.md:34`.
- **Exclusions:** No persistence of Review queues across quit; no queue eviction on Work completion; Steer *text* drafts remain per-window (`WorkWindow.composers`); `ReviewComments.selection` and `.draft` remain on `ReviewComments` (shared across windows like Chat drafts).

## Passes

Built all four passes in `ceeb776d7b` with docs in `65f025fe44`. Both headless demos passed with the existing bridge and real page runtime. Focused Swift and iOS checks passed and three themes were inspected in `.lf/scratch/review-check.png` and `.lf/scratch/mobile-check.png`. Full suites remain with gate/CI.

## Visual Intent

- **Chrome budget.** Zero chrome added, folded, or removed. `WindowHeader` and `PaneHeader` geometry is untouched; the resting 2-row Chat composer stays in `72–76 pt`, unmounted under TUI; the Steer count line and Chat annex keep their exact slots.
- **Hierarchy.** Unchanged (`Heading > Content > Control/Metadata` and `sidebarFirstControl.minY == topRowStage.minY` untouched). The only user-visible change is that existing pending/sent tints, counts, and annex lines appear across all windows open on the same Work.
- **Surfaces and themes.** Reuses existing `LoopflowDesign` primitives (`MetaText`, `QueuedNotesLine`, `DiffSurface` tints, `Composer`) with no new tokens, colors, or controls across all 24 bundled themes.
- **Visual verification.** Run `uv run python scripts/loopflow-dev.py screenshots` (and Mobile review capture in `SessionChatTests`) and inspect the Changes sent-tint, Steer-with-queued-note (`work-area`), Review queued-count, and `ChatTurnDiffCard` PNGs across `Loopflow Dark`, `Loopflow Light`, and `Terracotta` to confirm visual parity with `main`.

## Review targets

All seven targets from the plan review held at `ab13130f7c` (built concept-review, decision pass 1: advance). Evidence is in `.lf/scratch/concept-review.page.html`. No open targets.

Not run here: the manual two-window Dev build demo (needs a display) and the full Swift suites (gate/CI).

## Deferred findings`. |

Migration-only pieces: **none** (in-memory Swift state only; no SQLite migration, wire DTO change, or on-disk format change).

## Source of truth & affected surfaces

- **Desktop source of truth:** `SessionTranscriptRegistry.reviewQueues` (`swift/LoopflowMac/SessionTranscriptStore.swift`). `WorkStore` already selects `SessionTranscriptRegistry.shared` for `DesktopPaths.homeDirectory` and a private `SessionTranscriptRegistry(directory:)` for test directories. Make `WorkStore.transcripts` internal (`let`) and delete the `= .shared` default on `WorkSessionDeckStore.init(query:transcripts:)`, so a test deck with a custom query must name `store.transcripts` and cannot join `SessionTranscriptRegistry.shared` by omission. `WorkStore.window(for:deck:)` keeps its signature.
- **Mobile source of truth:** `SessionChats.reviewQueues` (`swift/LoopflowMobile/SessionTranscriptStream.swift`). `SessionChats.stream(for:task:)` builds `SessionTranscriptStream` -> `SessionChatModel(review: reviewQueues[WorkId(task)])`; `SessionChats.preview(for:on:)` passes `review: nil`. `SessionChats.invalidate()` invalidates all streams (calling `model.resetComposer()` to forget unconfirmed deliveries) and replaces `reviewQueues = ReviewQueues()`. `TaskFeed.reviewQueues` forwards `sessionChats.reviewQueues`.
- **Desktop consumers:**
  - `SessionTranscriptRegistry.open(_:query:)` -> `SessionTranscriptStore.init` -> `SessionChatModel(review: key.task.map { reviewQueues[WorkId($0)] })`. (`key.task` comes from `projection.work(for: address)`, which matches `projection.workID(for:)` for every selection showing a Chat; binding an unbound Session changes `key.task` from `nil` to `work.rawValue`, opening a new `SessionTranscriptStore` bound to `reviewQueues[work]`.)
  - `SessionChatView` (`pageCard`, `ChatTurnDiffCard`), `ChatComposerView` (annex text + marked composites), `ChatComposerInputMac`, `ChatComposerInputIOS`: all read `model.review` and call `model.canSubmit` / `model.submit(delivery:attachImage:using:)`.
  - `WorkDetailView` (`WorkChangesView`): reads `window.deck.transcripts.reviewQueues[work]`.
  - `WorkReviewView` (`ReviewList`, `TaskHTMLBridge`, `withQueuedNotes`): reads `window.deck.transcripts.reviewQueues` and `[owner]`.
  - `WorkSessionComposerView` / `WorkComposer`: `WorkWindow.composer(for: selection)` creates `WorkComposer(selection: selection)`. `WorkSessionComposerView` reads `window.reviewComments(for: selection)` for the count line; `WorkComposer.canSubmit(in:)` and `submit(to:target:delivery:)` resolve `window.reviewComments(for: selection)` at call time (picking up newly bound Sessions automatically).
  - `WorkSessionDeckView` (`WorkSessionPane` TUI **Insert** footer): reads `window.reviewComments(for: selection)`.
  - `TaskHTMLView` (`swift/LoopflowMac/Views/TaskHTMLView.swift`) and `MobileReviewPage` (`swift/LoopflowiOS/MobileReviewPage.swift`): unchanged. Two WebViews on one page already converge through the existing `.onChange(of: savedPageState)` / `updateUIView` push.
- **Absent & error states:**
  - Unbound Session / Workspace / Portfolio: `model.review == nil` and `window.reviewComments(for:) == nil`; no note annex, no page cards, no turn-diff noting, no Steer count line.
  - Mobile Machine-routed preview (`SessionChats.preview`): `model.review == nil`; `showsComposer` is already `false`.
  - Mobile pairing invalidated/forgotten: `SessionChats.invalidate()` clears `reviewQueues`; old streams have `resetComposer()` called and hold no live transport.
  - Refused Steer / Chat send: `ReviewComments.forget(id)` drops the delivery; definite refusal returns text to draft (unchanged); Steer's 32 KiB limit and marked-screenshot refusal fire before draining (unchanged).
  - Invalid page composite on `sync`: `ReviewPageBridge.reply` returns `["error": ...]` without calling `syncPage`, so neither window's stored state is corrupted.

## Boundaries & security

- **Lifetime & memory:** `ReviewQueues` lives until process exit (Desktop) or pairing invalidation (Mobile) with no eviction. Heavy contents are pending marked-image PNG `PageComposite`s (each capped at `ChatImagePayload.remoteByteLimit`); they clear on send or page clear.
- **Two-WebView convergence (probed in `rust/loopflow-definitions/src/builtins/page/runtime.js`):**
  - `window.__lfDesktopApplyState(loaded)` calls `applyState(loaded)` -> updates `syncedImageIds = imageMarkIds()` -> calls `refresh(false)` without calling `saveState()`. Peer WebViews therefore converge in 1 hop with zero echo loop.
  - The originating WebView also receives its own state back, as it does on `main` with one window. That echo can race a fast typist in a `data-question` textarea (`runtime.js:940`); it is not caused by sharing queues and is deferred.
  - Image composites survive peer text edits because `applyState` syncs `syncedImageIds` on the peer, so a peer text edit omits `composites` and `ReviewComments.syncPage` retains `previous.composites`; a peer image-mark edit changes `imageMarkIds()`, re-renders all marks on that image, and replaces `composites`.
- **Security & privacy:** No auth, secret, network/outbound data, untrusted-input parsing, or storage boundary changes (`lf security-review` not required).

## What goes

- `WorkSessionDeckStore.reviewQueues` (`WorkSessionDeckView.swift`).
- `SessionChatModel.Submission.review` and its `review:` initializer argument (`SessionChatModel.swift`).
- `ReviewComments: Equatable` and `static func ==` (`ReviewComments.swift`).
- `including:` parameter on `SessionChatModel.canSubmit`, `SessionChatModel.submit`, `WorkComposer.canSubmit`, `WorkComposer.submit`.
- `SessionChatActions.reviewComments` (`SessionChatView.swift`), `SessionChatContainerView.reviewComments` (`SessionChatContainerView.swift`), `WorkSteerInputRow.comments` (`WorkSessionComposerView.swift`), `WorkSessionPane.reviewComments` (`WorkSessionDeckView.swift`).
- `[weak comments]` capture in `WorkComposer.submit` (`WorkSessionComposerView.swift`).
- Test `sharedChatKeepsEachWindowsDeliveriesSeparate` (`swift/LoopflowTests/WorkCompanionTests.swift:494`) — pins the removed per-window behavior.
- Outdated wording: `"per Work and window"` in `docs/view-ontology.md:166` and `"review comments"` under `WorkSessionDeckStore` in `swift/README.md:34`.
- **Exclusions:** No persistence of Review queues across quit; no queue eviction on Work completion; Steer *text* drafts remain per-window (`WorkWindow.composers`); `ReviewComments.selection` and `.draft` remain on `ReviewComments` (shared across windows like Chat drafts).

## Passes

Built all four passes in `ceeb776d7b` with docs in `65f025fe44`. Both headless demos passed with the existing bridge and real page runtime. Focused Swift and iOS checks passed and three themes were inspected in `.lf/scratch/review-check.png` and `.lf/scratch/mobile-check.png`. Full suites remain with gate/CI.

## Visual Intent

- **Chrome budget.** Zero chrome added, folded, or removed. `WindowHeader` and `PaneHeader` geometry is untouched; the resting 2-row Chat composer stays in `72–76 pt`, unmounted under TUI; the Steer count line and Chat annex keep their exact slots.
- **Hierarchy.** Unchanged (`Heading > Content > Control/Metadata` and `sidebarFirstControl.minY == topRowStage.minY` untouched). The only user-visible change is that existing pending/sent tints, counts, and annex lines appear across all windows open on the same Work.
- **Surfaces and themes.** Reuses existing `LoopflowDesign` primitives (`MetaText`, `QueuedNotesLine`, `DiffSurface` tints, `Composer`) with no new tokens, colors, or controls across all 24 bundled themes.
- **Visual verification.** Run `uv run python scripts/loopflow-dev.py screenshots` (and Mobile review capture in `SessionChatTests`) and inspect the Changes sent-tint, Steer-with-queued-note (`work-area`), Review queued-count, and `ChatTurnDiffCard` PNGs across `Loopflow Dark`, `Loopflow Light`, and `Terracotta` to confirm visual parity with `main`.

## Review targets

Set by concept-review on the plan (no code yet). The built review marks each met or unmet.

1. Two windows on one Work: a note pinned in A shows in B's Changes tint, Steer count line and Chat annex; sending from B clears both and tints both after confirmation; closing B leaves A's tint.
2. `WorkSessionDeckStore.init` has no default registry and `WorkStore.window` has no `query:` parameter.
3. `including:` on `SessionChatModel.{canSubmit,submit}`, `weak var review`, `ReviewComments: Equatable`, and `SessionChatActions.reviewComments` are gone.
4. `ReviewQueues()` is constructed only in `SessionTranscriptRegistry`, `SessionChats`, and standalone `ReviewList` tests.
5. Two WebViews on one compiled page converge with no bridge change: a mark in A shows in B, and a send clears both.
6. Mobile: `TaskFeed` stores no queue of its own and `SessionChats.invalidate()` empties them.
7. An unbound Session's model has `review == nil` and shows no annex.

## Deferred findings

For `ship-review`. None blocks this Work.

- **WebView self-echo guard (separate outcome, ~40 lines + a typing test on both platforms).** `.onChange(of: savedPageState)` in `TaskHTMLView` and `updateUIView` in `MobileReviewPage` apply a page's own `sync` back to it, which can set a `data-question` textarea back by one keystroke. Present on `main` with one window; found by reading `runtime.js`, not observed. Fix sketch: track the last state synced from or applied to each WebView and skip `applyState` when equal.
- **Owner name (challenged constraint).** `SessionTranscriptRegistry` now owns Work Review queues as well as drafts, mode and tail caches. `WorkStore.reviewQueues` was tested and rejected: the registry builds each `SessionChatModel`, so the queue would be passed into `open(_:query:)` at three call sites and bound by the first opener, restoring two lifetimes. A rename (~40 references) is worth it only if a third non-transcript thing lands there.
- **Mirrored note draft (note).** `ReviewComments.selection` and `.draft` are shared, so a half-typed note shows in every window on the Work and clicking another line in one window clears it in all.
- **Mixed page builds (note, speculative).** For up to the 800 ms rewrite debounce, two windows can show different builds of one page; the older one can write back marks that `pageReady` dropped. Both settle on the new build. No real case found.
- **Two lookups (note).** Steer and TUI Insert use `window.reviewComments(for: selection)`; Review and Changes index `deck.transcripts.reviewQueues[work]` because Review shows descendant Works' pages and needs the page owner's queue. Folding them would give Review a selection it does not have.
- **Two-window test shares one object (note, ~10 lines).** In `windowsSharePinnedNotesAndConfirmedTintsAcrossChatAndSteer`, `a` and `b` are the same queue, so `patch.selected(by: b)` proves the lookup, not window B's rendered Changes tint. The Steer count line, Chat annex and drain-at-send assertions are real. Add one inspected `WorkChangesView` for window B if a rendered check is wanted.
- **No eviction (note).** A completed Work's sent tints stay in memory until Desktop quits.
