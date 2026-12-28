# Sent Review notes live on the Work's queue

Task 7f137d. Follow-up to PR #2342 (ship-review f1, choice 2a). Indivisible change, one PR,
Swift only (`desktop` flow). No Rust, wire, or storage changes.

## Outcome & demo

One rule: **the queue that holds a note also remembers where it went.**

1. `ReviewComments` records each drain of `.lines` notes as a `ReviewDelivery` and exposes
   confirmed deliveries via `sent`. Changes and Chat read tints and status rows from the
   queue alone — no `SessionTranscriptRegistry` scan.
2. Desktop TUI **Insert** records a `.terminal` delivery, so pinned lines stay tinted in
   Changes after the paste and Chat turn diff cards say **Inserted HH:MM** under the line
   (the terminal accepted a paste; nothing claims the agent received it).
3. Desktop's Steer field (`WorkSessionComposerView`, shown on ended-headless Session panes
   and zero-Session Work/Areas) reads and drains the same `ReviewComments` queue: one quiet
   `MetaText` line counts waiting notes, **Steer** enables with notes alone whenever a live
   Session is reachable, and notes ride the Steer body in the same format Chat uses.

### Interactive demo (Desktop Dev build)

1. **TUI Insert keeps tint**: on a Work with a live interactive Session and a changed file,
   open **Companion → Changes**, click a line, write a note, and click **Pin note** (line
   tints). Switch the Session pane to **TUI** (`1 note ready for your next message`), click
   **Insert**. The note pastes at the prompt, the TUI footer clears, and **the line in
   Changes stays tinted** (before: tint cleared on paste).
2. **Steer field drains queue**: open an Area/parent Work with live child Sessions (or a
   Work viewing an ended-headless Session while another live Session is reachable on its
   subtree) and pin a note in **Changes** or **Review**. The Steer field shows
   `1 note goes with your next message` and enables **Steer** with an empty input. Send.
   The receipt shows the server's delivery sentence, the queue clears, pinned lines stay
   tinted, and the reached Session receives the formatted note (before: the note sat in the
   queue with no exit from the Steer field).

### Headless acceptance check

```bash
uv run python scripts/test.py --swift --ios
```

Passes with zero skipped/broken callers across `Loopflow`, `LoopflowMac`, `LoopflowTests`,
and `LoopflowiOSTests`, plus visual screenshot verification via
`uv run python scripts/loopflow-dev.py screenshots`.

## Noun inventory

No storage, SQL, or wire-DTO migration pieces exist; every noun below is in-memory Swift
client state.

| Noun | Disposition | Distinct behavior / replacement |
|---|---|---|
| `ReviewComments` | **survives** | Canonical per-Work, per-window (or Mobile feed) owner of pending `items`, `pageStates`, and now `deliveries` / `sent`. |
| `ReviewQueues` | **survives** | Per-window / per-feed `[WorkId: ReviewComments]` map shared by Review, Changes, Chat, TUI, and Steer field. |
| `ReviewComment` | **survives** | Single `.lines` or `.page` note with original selection and line-text anchor for re-anchoring across diff refreshes. |
| `ReviewDelivery` | **survives** (new) | One batch of `.lines` notes drained together under one request ID (`id`), `route`, and confirmation timestamp (`at: Date?`), so confirm/forget operates atomically per send or paste. |
| `ReviewDelivery.Route` | **survives** (new) | Distinguishes `.message` (stamped only on Machine receipt → `Sent HH:MM`) from `.terminal` (stamped on terminal paste → `Inserted HH:MM`). |
| `QueuedNotesLine` | **survives** | Reusable sentence/count formatter (`sentence(count:destination:)`) and action footer for Review pages and TUI. |
| `WorkComposer` | **survives** | Steer-field draft, busy, and receipt owner; `submit(to:target:delivery:including:)` takes the target the view already resolved and the queue, so notes drain without a separate draft store. It remembers the request ID and a weak queue reference of its current receipt so a taken-back Steer forgets its delivery. |
| `draftTarget` guard in `WorkComposer.submit` | **deleted** | The one production caller (`WorkSteerInputRow.submit`) always holds `target = draftTarget ?? defaultTarget`; `submit` takes it as a required argument. `draftTarget` itself survives for `edit` / `stage` / **Clear draft**. |
| `Submission.lineNotes` | **deleted** | Collapsed into `ReviewDelivery.notes` on `ReviewComments`. |
| `Submission.savedAt` | **deleted** | Collapsed into `ReviewDelivery.at` on `ReviewComments`. |
| `SessionChatModel.sentLineNotes` | **deleted** | Collapsed into `ReviewComments.sent`. |
| `SessionTranscriptRegistry.sentLineNotes(for:)` | **deleted** | Collapsed into `ReviewComments.sent` on `deck.reviewQueues[work]`. |
| `CompanionPatch.selected(by:sent:)` (`sent:` arg) | **deleted** | Collapsed into `CompanionPatch.selected(by: comments)` reading `comments.items` and `comments.sent`. |
| `ChatTurnDiffCard.model` | **deleted** | Only existed to pass `model.sentLineNotes`; collapsed into `comments?.sent`. |
| `ChatTurnDiffFile.sent` | **deleted** | Collapsed into `comments?.sent`. |
| `ReviewComments.insert(into:)` (routeless) | **deleted** | Replaced by `insert(as:route:into:)`. |

## Source of truth & affected surfaces

**Canonical record:** `ReviewComments` inside `ReviewQueues[work]` (`WorkSessionDeckStore.reviewQueues`
on Desktop; `TaskFeed.reviewQueues` on Mobile).

```swift
// swift/Loopflow/Models/ReviewComments.swift
public struct ReviewDelivery: Identifiable, Equatable, Sendable {
    public enum Route: Equatable, Sendable { case message, terminal }
    public let id: String            // Chat/Steer request ID, or fresh UUID for Insert
    public let route: Route
    public let notes: [ReviewComment] // `.lines` comments only
    public fileprivate(set) var at: Date?
}

// on ReviewComments
public private(set) var deliveries: [ReviewDelivery] = []

public var sent: [(note: ReviewComment, route: ReviewDelivery.Route, at: Date)] {
    deliveries.flatMap { delivery -> [(note: ReviewComment, route: ReviewDelivery.Route, at: Date)] in
        guard let at = delivery.at else { return [] }
        return delivery.notes.map { ($0, delivery.route, at) }
    }
}

public func insert(as id: String = UUID().uuidString, route: ReviewDelivery.Route,
                   into conversation: (String) throws -> Bool) rethrows
public func confirm(_ id: String, at date: Date = .now)
public func forget(_ id: String)
```

`insert(as:route:into:)` keeps its atomicity contract: if `items.isEmpty`, no-op; if the
closure throws or returns `false`, `items`, `pageStates`, and `deliveries` remain untouched.
When the closure returns `true`, it snapshots `let lineNotes = items.filter { $0.original != nil }`,
clears `items`, trims `pageStates` through `sentPageState`, and if `!lineNotes.isEmpty`
appends `ReviewDelivery(id: id, route: route, notes: lineNotes, at: route == .terminal ? .now : nil)`.
Page comments do not enter `deliveries` (they tint nothing; `pageStates` already tracks
their sent state).

### Writers

1. **Chat (`SessionChatModel`)**:
   - `submit` calls `comments?.insert(as: id, route: .message) { note in draft.text = ChatDraft.join(draft.text, note); return true }`.
   - Tracks `@ObservationIgnored private var reviewQueues: [String: () -> ReviewComments?] = [:]`
     (weak closure per request ID when a `comments` queue had line notes or was passed, so
     process-wide `SessionTranscriptRegistry.shared` never retains a closed window's
     `ReviewComments`).
   - `send` `.saved` and `apply(_ receipt:, forRequest:)` call `reviewQueues[id]?()?.confirm(id)`.
     Keep the mapping after `.saved` so a later **Dismiss** clears the tint.
   - `send` `.failed` (first-attempt `SteerRejected`), `dismiss(id)` (including held-on-ended-headless
     auto-dismiss in `machineAnswered`), and `resetComposer()` remove the mapping and call
     `forget(id)`.
   - Held and `.unconfirmed` submissions (including rejected resends, which remain
     `.unconfirmed`) keep their delivery unstamped (`at == nil`), leaving no tint until
     confirmed or dismissed.
2. **TUI Insert (`WorkSessionPane.insertNotes`)**:
   - Calls `try comments.insert(route: .terminal) { ... }`. Stamped immediately on paste
     acceptance; throwing leaves queue, marks, and deliveries intact.
3. **Steer field (`WorkSessionComposerView` / `WorkComposer`)**:
   - View computes `let comments = window.store.projection.workID(for: selection).map { window.deck.reviewQueues[$0] }`
     (matches `WorkSessionPane.reviewComments`; `nil` for unbound Sessions/Workspaces or
     `.portfolio`).
   - Inside `if let target` (never when `showsField == false` in `fallbackFooter`), renders
     `QueuedNotesLine.sentence(count: comments.items.count, destination: nil)` as a quiet
     `MetaText` above `WorkSteerInputRow` when non-empty.
   - `WorkSteerInputRow` enables send when `!composer.busy && (composer.hasDraft || hasNotes) && canSend`.
   - `WorkComposer.submit(to window:, target: WorkSteerTarget, delivery: SteerDeliveryMode = .immediate, including comments: ReviewComments? = nil)`:
     - `target` is required: `WorkSteerInputRow` already holds it (`draftTarget ?? defaultTarget`).
       Guard is `!busy, hasDraft || hadNotes`; no fallback to `draftTarget`. Update the eight
       test callers to pass the target rather than keeping an optional parameter for them.
     - Before touching `receipt` or `comments`, if `hadNotes`:
       1. `try await comments.savedImages(using: nil)` — refuses queues containing marked
          screenshots whole with `"Marked images need a Session checkout."`, posting a notice
          and leaving queue and draft untouched.
       2. `try comments.insert(as: requestID, route: .message)` joining `sentDraft` and `note`
          through `Self.stagedText`, so an over-32 KiB body throws `WorkDrop.Failure.tooLarge`
          before draining the queue.
     - Sends `body` with `requestID`.
     - `.saved` → `comments?.confirm(requestID)`.
     - Definite refusal (`ServerError.isDefiniteRefusal`) → `comments?.forget(requestID)`; if
       `hadNotes` and `editRevision == revision`, puts the joined `body` (plus any mid-send
       drop) into `draft` via `edit(..., to: target)` so drained notes survive as text;
       posts notice.
     - Unconfirmed error → `comments?.forget(requestID)` (no later reconciliation exists on
       `WorkComposer`, so unconfirmed leaves no tint; `receipt = .unconfirmed(body)` already
       displays the body).
     - Mid-send draft/drop cleanup preserves drops even when `sentDraft` was empty (does not
       strip `dropSeparator` when `!hadSentDraft`).
   - **Taken back.** `WorkComposer` keeps `(requestID, weak comments)` for the delivery behind
     its current receipt. When `trackSteer` receives an update with `retractedAt != nil`
     (**Take it back** here, or a retraction from anywhere else), it calls
     `comments?.forget(requestID)`: a Steer no Session read never shows `Sent HH:MM`. The
     notes do not return to the queue, matching typed Steer text, which a retraction also
     does not restore. A `.claimed` retraction (a Session already read it) keeps the delivery.

### Readers & affected surfaces

- **Desktop Changes (`WorkChangesView` / `CompanionPatch.selected(by:)`)**: reads
  `comments.items + comments.sent.map(\.note)` and re-anchors each against the current patch.
- **Desktop & Mobile Chat diff cards (`ChatTurnDiffCard` / `ChatTurnDiffFile`)**: drops
  `model:` and `sent:`; reads `comments?.sent ?? []`. Renders `Sent HH:MM` for `.message`
  and `Inserted HH:MM` for `.terminal`. (Mobile inherits this automatically through shared
  `Loopflow` views; Mobile has no TUI Insert or Steer field.)
- **Review list & page footers (`ReviewList`, `QueuedNotesLine`)**: already observe
  `comments.items`; clearing on Steer send clears them automatically.
- **Docs** (updated in `write-docs`):
  - `docs/surfaces.md` (Review pages table & marked-screenshot note, Changes sent/inserted tints and clearing rule, Review pages footer, Answer and Steer queue drain, Per-turn checkout diff cards, and Insert queued notes in TUI)
  - `docs/view-ontology.md` (Queued Review notes row)

### Absent, error, and scope semantics

- **Unbound Session/Workspace or `.portfolio`**: `workID(for: selection)` is `nil` →
  `comments` is `nil` → Steer field hides the note line and behaves as today.
- **Zero reachable live Sessions (`canSend == false`)**: Steer field still shows the count
  line when notes are queued, while the send button stays disabled.
- **Failed / unconfirmed sends**: never stamp `at`, so they never tint Changes or Chat.
- **Relaunch**: in-memory only; relaunch clears `deliveries` and `items`.
- **Multi-window**: sent state now matches pending queue scope (per window, not process-wide
  `SessionTranscriptRegistry`).
- **One end-of-life rule**: a sent tint lasts as long as its receipt stands. Chat **Dismiss**
  and a taken-back Steer forget the delivery; **Insert** has no receipt, so its tint lasts
  until relaunch or until the anchored lines are rewritten/ambiguous. A saved Steer that is
  not taken back lasts the same way.
- **Chat cards are Work-scoped, in one window too**: Session A's turn diff card shows
  `Sent HH:MM` / `Inserted HH:MM` for a note that left through Session B's Chat, B's
  terminal, or the Steer field. The label states what happened to the note, not that this
  conversation received it. (Before: a card showed only notes sent from its own Chat.)

## Boundaries & security

- **Message size**: `WorkComposer` enforces `WorkDrop.textLimit` (32 KiB) via `stagedText`
  inside the `insert` closure so oversized notes throw before mutating the queue.
- **Marked screenshots on Steer**: refused whole (`savedImages(using: nil)`) because a Work
  Steer can target Sessions across multiple checkouts/Machines with no single checkout to
  save images in. Nothing is silently dropped from the queue.
- **Memory lifetime**: `SessionChatModel` stores weak queue closures keyed by request ID,
  preventing closed Desktop windows from leaking `ReviewComments` through the process-wide
  `SessionTranscriptRegistry.shared`.
- **Evidence boundary**: `Sent HH:MM` appears only after a Machine receipt; terminal paste
  explicitly reads `Inserted HH:MM`.
- **Security & privacy**: pure client-side Swift state/UI refactor; no changes to auth,
  secrets, credential forwarding, outbound network payloads/endpoints, telemetry, or release
  publishing. `lf security-review` is not needed.

## Visual Intent

- **Chrome budget.** No new pane, header, or control strip. `WorkSessionComposerView` adds at
  most one `MetaText` line inside its existing `Composer` block above `WorkSteerInputRow`
  while `comments.items` is non-empty, and unmounts it at zero. Resting height stays minimal
  when empty; TUI footer and Chat composer are unchanged.
- **Hierarchy.** The Steer input field and accent send button remain primary; the queued-note
  sentence sits at `Typography.meta` (`textSecondary`, `.monospacedDigit()`), left-aligned
  with the target line, with no extra button (the accent send button is the sole action).
  `Heading > Content > Control/Metadata` and `sidebarFirstControl.minY == topRowStage.minY`
  are untouched.
- **Surfaces and themes.** Reuses `Composer`, `MetaText`, `QueuedNotesLine.sentence`,
  `LoopflowButtonStyle(.accent)`, and existing `palette.diffLine(selected:)` tint. Zero new
  colors, pills, dots, cards, or leading stripes across all 24 bundled themes.
- **Visual verification.** Run `uv run python scripts/loopflow-dev.py screenshots` and inspect
  the rendered PNGs directly across `Loopflow Dark`, `Loopflow Light`, and `Terracotta` for:
  - `stage-4-review` (Changes sent tint, now seeded through `comments.sent`),
  - `pinned-diff` (Desktop + Mobile Chat diff card),
  - `work-area` (or a dedicated queued-Steer scene) showing `WorkSessionComposerView` with a
    queued note and enabled send button.

## What goes

Delete in the same change (do not maintain or bridge):
- `SessionChatModel.Submission.lineNotes`, `SessionChatModel.Submission.savedAt`,
  `SessionChatModel.sentLineNotes`.
- `SessionTranscriptRegistry.sentLineNotes(for:)`.
- `sent:` parameter on `CompanionPatch.selected(by:sent:)` and `ChatTurnDiffFile`.
- `model:` property on `ChatTurnDiffCard` (and its argument in `SessionChatView`).
- Routeless `ReviewComments.insert(into:)`.
- Stale docs prose in `docs/surfaces.md` claiming TUI **Insert** clears the pinned tint, and
  "The note text and time stay in Chat" (they now show in every Chat of the Work). The
  clearing sentence becomes: **Dismiss** on the Chat receipt, **Take it back** on a Steer, or
  relaunching Desktop clears the sent tint.
- The `draftTarget` fallback guard in `WorkComposer.submit`.

Must survive unchanged:
- `sentPageState` (`nextMark`, `reported` receipts) and `pageReceipts()` suffix in `insert`.
- `draftChanged` cancellation/edit guard in `savedImages`.
- Line re-anchoring of pending and sent tints across **Refresh changes**.
- `WorkComposer` observation-flag stability (`hasDraft`, `busy`), mid-send drop preservation,
  and zero preview RPCs on `.session` targets.

Exclusions:
- No persistence of sent notes across relaunch.
- No "Clear sent notes" button in Changes.
- No saving marked screenshots from the Steer field.
- No new Mobile Steer/Insert surfaces.

## Passes (one PR, riskiest first)

1. **Move sent state onto `ReviewComments` and delete old paths.**
   Add `ReviewDelivery` (`Route`), `deliveries`, `sent`, `insert(as:route:into:)`, `confirm`,
   and `forget` on `ReviewComments`. Wire `SessionChatModel` via weak queue closures across
   `submit`, `send`, `apply(_:forRequest:)`, `dismiss`, and `resetComposer`. Switch
   `WorkChangesView`, `CompanionPatch.selected(by:)`, `ChatTurnDiffCard`, and `ChatTurnDiffFile`
   to read `comments.sent`. Delete `Submission.lineNotes`, `Submission.savedAt`,
   `SessionChatModel.sentLineNotes`, and `SessionTranscriptRegistry.sentLineNotes(for:)`.
   Update all existing callers and tests (`WorkCompanionTests`, `ChatTurnDiffTests`,
   `WorkReviewTests`, `SessionChatTests`, `OffscreenSnapshotHarnessTests`).
2. **TUI Insert keeps tint + `Inserted HH:MM` status.**
   Update `WorkSessionPane.insertNotes` to pass `route: .terminal`. Render `Inserted HH:MM`
   vs `Sent HH:MM` in `ChatTurnDiffFile`. Add `insertKeepsPinnedTint` in `WorkCompanionTests`
   (or `WorkReviewTests`) and status-label assertions in `ChatTurnDiffTests`.
3. **Drain queue from `WorkSessionComposerView`, update docs, and visually verify.**
   Pass `comments` and `target` in `WorkSessionComposerView` / `WorkSteerInputRow` /
   `WorkComposer.submit`; render the `MetaText` count line; enforce composite refusal, 32 KiB
   limit before drain, refusal draft recovery, unconfirmed forget, taken-back forget, and
   empty-draft drop safety. `submit` takes a required `target`.
   Add unit/view tests beside `DesktopCheckpointSteerTests`. Update `docs/surfaces.md` and
   `docs/view-ontology.md`. Add/update snapshot coverage in `OffscreenSnapshotHarnessTests`,
   run `uv run python scripts/test.py --swift --ios`, and inspect screenshots in Loopflow
   Dark, Loopflow Light, and Terracotta.

## Deferred findings

For `ship-review`. None blocks the outcome; all are reversible.

- **Route names the medium, not the destination.** `ReviewDelivery.Route` is `.message` /
  `.terminal`; it does not say which Session received the note. Alternative: carry the
  Session (or Work) on the delivery and have each Chat card show only deliveries that reached
  its Session. Cost: one field, one filter, and `ChatTurnDiffCard` needs its Session ID again.
  Taken: Work-scoped cards, stated under "Absent, error, and scope semantics".
- **The queue is per window; the Chat draft is process-wide.** "Your next message" is draft
  plus notes, and the two halves have different scopes: a draft typed in window A appears in
  window B, a pinned note does not. That mismatch is why `SessionChatModel` needs the
  request-ID → weak-queue table. Moving `ReviewQueues` beside `SessionTranscriptRegistry`
  would delete the table and `submit(including:)`. Separate outcome (touches Mobile's
  `TaskFeed.reviewQueues` and every `reviewQueues` reader); no real two-window case found yet.
- **A queue with marked screenshots cannot leave through the Steer field** but the count line
  still says the notes go with the next message. Note only; questions.md 2 holds the
  alternative.
- **A taken-back Steer drops its notes** (and its typed text, today). Returning both to the
  composer is more behavior, not this Task.

