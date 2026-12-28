# Sent Review notes live on the Work's queue

Task 7f137d. Follow-up to PR #2342 (ship-review f1, choice 2a). Indivisible change, one PR,
Swift only (`desktop` flow). No Rust, wire, or storage changes.

## Observations (HEAD e073c31e)

- A Work's queued notes live in one `ReviewComments` per Work per window (`ReviewQueues`).
  What happened to them after they left lives somewhere else: `SessionChatModel.Submission`
  carries `lineNotes` and `savedAt`, exposed as `sentLineNotes`.
- Changes rebuilds the Work-wide view by scanning every open transcript:
  `SessionTranscriptRegistry.sentLineNotes(for:)` filters stores by `key.task`.
- TUI **Insert** drains the queue with `ReviewComments.insert(into:)` and has no Submission,
  so pinned Changes tints vanish the moment the terminal accepts the paste. The docs record
  this as behavior (`docs/surfaces.md` Changes paragraph).
- The Steer field (`WorkSessionComposerView`: ended-headless Session panes and zero-Session
  Work) never reads the queue. Notes pinned on such a Work have no exit until a live Chat or
  TUI exists; nothing on that pane says they are waiting.
- Submissions survive until **Dismiss** or relaunch, which is the whole lifetime of a sent tint.

## What to build

One rule: **the queue that holds a note also remembers where it went.**

1. `ReviewComments` records each drain as a delivery and exposes the notes that left.
   Changes and Chat read tints and "Sent" rows from the queue alone.
2. TUI **Insert** records a delivery, so pinned lines stay tinted after the paste, and the
   Chat diff card says **Inserted HH:MM** under the line (the terminal accepted a paste;
   nothing claims the agent received it).
3. The Steer field drains the same queue: one quiet line counts the waiting notes, **Steer**
   enables with notes alone, and the notes ride the Steer body in the same one-line format
   Chat uses.

## Demo

Desktop Dev build, a Work with a live Session and a changed file.

1. **Companion → Changes**: click a line, write a note, **Pin note**. Line tints.
2. Session pane in **TUI**: footer reads `1 note ready for your next message`. Click **Insert**.
   The note is at the prompt, the footer is gone, **the line in Changes is still tinted**
   (before: tint cleared).
3. On a Work whose only Session ended headless (or an Area with child Sessions), pin a note.
   The Steer field shows `1 note goes with your next message`; **Steer** is enabled with an
   empty field. Send. The receipt shows the delivery sentence, the line stays tinted, and the
   reached Session's transcript contains `` `path:L7` (after, <rev>) <note> ``
   (before: the note sat in the queue with no way out).

## Data structures

In `swift/Loopflow/Models/ReviewComments.swift`:

```swift
/// Line notes that left the queue together, and how.
public struct ReviewDelivery: Identifiable, Equatable, Sendable {
    public enum Route: Sendable { case message, terminal }
    public let id: String            // Chat or Steer request ID; a fresh UUID for Insert
    public let route: Route
    public let notes: [ReviewComment]   // `.lines` comments only
    public fileprivate(set) var at: Date?   // nil until the Machine saves a `.message`
}

// on ReviewComments
public private(set) var deliveries: [ReviewDelivery] = []
public var sent: [(note: ReviewComment, route: ReviewDelivery.Route, at: Date)]  // confirmed only, in order
```

`.terminal` is stamped when the terminal accepts the paste — that acceptance is all the
evidence there is. `.message` stays unstamped until a receipt arrives, so failed or
unconfirmed sends leave no tint, as today. Page comments are not recorded: they tint nothing,
and their sent state already lives in `pageStates`.

Deleted in exchange: `Submission.lineNotes`, `Submission.savedAt`,
`SessionChatModel.sentLineNotes`, `SessionTranscriptRegistry.sentLineNotes(for:)`.

## Key functions

```swift
// ReviewComments — replaces insert(into:)
public func insert(as id: String = UUID().uuidString, route: ReviewDelivery.Route,
                   into conversation: (String) throws -> Bool) rethrows
public func confirm(_ id: String, at: Date = .now)   // Machine saved the message
public func forget(_ id: String)                     // Dismiss, rejection, composer reset
```

`insert` keeps its contract (nothing changes unless the closure returns `true`; a throw leaves
queue and marks intact), then appends a delivery when any line notes left.

- **Chat** (`SessionChatModel`): `submit` calls `insert(as: id, route: .message)`. The model
  keeps `@ObservationIgnored private var reviewQueues: [String: ReviewComments]` (request ID →
  the queue it drained) so `send` / `apply(_:forRequest:)` call `confirm`, and `dismiss`,
  a `.failed` send, and `resetComposer` call `forget`. Held and unconfirmed stay unstamped.
- **Insert** (`WorkSessionPane.insertNotes`): `insert(route: .terminal)`. No other change.
- **Steer field** (`WorkComposer.submit(to:target:delivery:including:)`): the view passes its
  resolved target and `deck.reviewQueues[work]` for `projection.workID(for: selection)`.
  1. `try await comments.savedImages(using: nil)` — a queue holding marked screenshots is
     refused whole with the existing "Marked images need a Session checkout." notice; nothing
     is cut from the queue to make it fit.
  2. `insert(as: requestID, route: .message)` joins draft and notes through `stagedText`, so
     an over-32 KiB body throws before the queue changes.
  3. Saved → `confirm`. Definite refusal → the joined body becomes the draft and `forget`
     (same recovery as Chat: the words survive as text). Unconfirmed → `forget`; the
     receipt already shows the body.
  `WorkSteerInputRow` enables send on `hasDraft || !comments.items.isEmpty`.
- **Readers**: `CompanionPatch.selected(by: comments)` (drop `sent:`) and
  `ChatTurnDiffFile` (drop `sent:`; `ChatTurnDiffCard` drops `model:`) read `comments.sent`.
  Status text: `.message` → `Sent HH:MM`, `.terminal` → `Inserted HH:MM`.

## Behavior that shifts with the move

- A Chat diff card now shows notes sent from any Session of the Work, and inserted ones —
  the queue is per Work, so its history is too.
- Sent state follows the queue's scope (one window, one Mobile feed) instead of the
  process-wide transcript registry. A second Desktop window on the same Work no longer shows
  the first window's sent tint; its pending queue was already separate.
- An inserted or Steer-sent tint has no receipt to **Dismiss**. It clears on relaunch or when
  its lines are rewritten. See questions.md.

## Constraints

- Evidence stays honest: `Sent` only after a Machine receipt; a paste reads `Inserted`.
- No persistence: relaunch still clears sent state.
- `SessionChatModel` gains no view of other Sessions; it only confirms what it drained.
- Mobile inherits the Chat card change through shared views; it has no Insert or Steer field.

## Visual Intent

- **Chrome budget.** No new pane or header. The Steer composer gains one `MetaText` line
  above the input only while the Work's queue is non-empty; it unmounts at zero. Nothing is
  folded; the TUI footer and Chat composer are unchanged.
- **Hierarchy.** The Steer input still dominates the composer; the count is metadata weight,
  left-aligned with the target line, no button (the send button is the action).
- **Surfaces and themes.** Reuses `Composer`, `MetaText`, `QueuedNotesLine.sentence`,
  `LoopflowButtonStyle(.accent)`, existing `diffLine(selected:)` tint. No new colors, no
  pills, dots, or accent bars.
- **Visual verification.** `uv run python scripts/loopflow-dev.py screenshots` — inspect the
  Changes scene (sent tint, now seeded through the queue) and a Steer-field scene with a
  queued note in Loopflow Dark, Loopflow Light, and Terracotta.

## Verify (headless)

`uv run python scripts/test.py --swift` passes, with these tests carrying the change:

- `WorkCompanionTests.sentNotesFollowTheirLinesInChangesUntilDismissed` — rewritten against
  `comments.sent`; unconfirmed → empty, receipt → `[1, 2, 3]`, Dismiss → empty.
- `changesGathersSentNotesFromEverySessionOfThisWork` — two chat models draining one queue
  tint `[1, 2]`; another Work's queue tints only its own. No registry involved.
- New `insertKeepsPinnedTint`: `insert(route: .terminal)` accepted → `selected(by:)` unchanged
  and `sent.first?.route == .terminal`; a throwing closure leaves `items` and no delivery.
- New Steer-field tests beside `DesktopCheckpointSteerTests`: notes alone enable send and the
  steer body contains the note line; saved → tinted; definite refusal → body in draft, no
  tint; a queue with composites → notice, queue intact, no steer sent.
- `ChatTurnDiffTests`: status row reads `Sent …` for `.message` and `Inserted …` for `.terminal`.

## Delete — do not maintain

- `Submission.lineNotes`, `Submission.savedAt`, `SessionChatModel.sentLineNotes`.
- `SessionTranscriptRegistry.sentLineNotes(for:)` and the `sent:` parameters on
  `CompanionPatch.selected` and `ChatTurnDiffFile`; `ChatTurnDiffCard.model`.
- `ReviewComments.insert(into:)` in its routeless form.
- Docs sentences saying Insert clears the pinned tint (`docs/surfaces.md` Changes paragraph,
  "clears on Send or Insert" stays true of the queue; `docs/view-ontology.md` Queued Review
  notes row gains the Steer field).

Must survive: page-state handling in `insert` (`sentPageState`, receipts suffix), the
draft-changed guard in `savedImages`, re-anchoring of sent tints after **Refresh changes**.

## Slices (one PR, riskiest first)

1. `ReviewDelivery` on `ReviewComments`; Chat confirms/forgets through it; readers switch;
   old state and registry scan deleted; existing tests rewritten.
2. Insert records `.terminal`; `Inserted HH:MM` status.
3. Steer field: count line, send-with-notes, refusal recovery, tests.
4. Docs, snapshot seed in `OffscreenSnapshotHarnessTests`, screenshots.
