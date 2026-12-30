# One page, one queue — 43f204

Flow: `desktop`. Indivisible change, one PR, Swift + docs only (no storage, wire, or Rust changes).

## Outcome & demo

When a Session bound to Work T runs inside a Workspace bound to Work U and displays a compiled Review page (`lf page build` / `lf page show`), inline `ChatPageCard` choices and **Companion → Review** both write to the page owner's queue (`reviewQueues[pageOwner]`, which is U). When that owner is not the Session's own Work, the card tells the person where queued notes will go using the same `QueuedNotesLine` footer Review already renders (`1 note goes with your next message in <U title>` · **Open**).

**Headless acceptance demo:** mount a cross-bound fixture Session's Chat (Session bound to Work T, Workspace bound to Work U) with `CompanionFixture.pageTranscript`; press **Two viewers**; verify `reviewQueues[U].queued(onPage: path) == 1`, `reviewQueues[T].items.isEmpty`, and the card shows `1 note goes with your next message in <U title>` with an **Open** button; press **Open full page** and mount `WorkDetailView`; verify the WebKit page's `ready` handshake reports `choices.test.value == "viewers"`.

## Noun inventory

| Noun | Disposition | Reason / replacement |
|---|---|---|
| `ChatPages` | **survives** (new) | Single value bundling the page owner's `ReviewComments`, file reader, full-page opener, and optional `Elsewhere` destination so a card cannot hold a mismatched queue or split `read`/`open` optionals. |
| `ChatPages.Elsewhere` | **survives** (new, nested) | Carries foreign owner `title` and `open` navigation closure; `nil` iff the Session's own Work owns the page. |
| `SessionChatActions.readPage`, `.openPage` | **collapsed** | Merged into `SessionChatActions.pages: ChatPages?`. |
| `SessionChatContainerView.readPage`, `.openPage` | **collapsed** | Merged into `SessionChatContainerView.pages: ChatPages?`. |
| `ChatPageCard.comments: ReviewComments?` | **collapsed** | Replaced by non-optional `pages: ChatPages`; drops the `model.review != nil` precondition. |
| `pageFiles` (local in `WorkSessionPane.chatActions`) | **deleted** | Replaced by `let pages: ChatPages?` built once from `(files, projection.pageOwner(files, asking: key.task))`. |
| `SessionChatModel.review` | **survives** | Still owns the Session's own Work queue for the Chat composer and turn-diff notes; only pages stop borrowing it. |
| `WorkTreeProjection.pageOwner(_:asking:)` | **survives** | Single Workspace-first, asking-Work-fallback owner predicate shared across Chat cards, link routing, and Review. |
| `ReviewQueues` (`deck.transcripts.reviewQueues[work]`) | **survives** | Shared per-Work in-memory comment queue across Desktop windows (and Mobile pairing). |
| `QueuedNotesLine` | **survives** | Existing footer primitive (`MetaText` + quiet **Open** button) reused verbatim by `ChatPageCard` when `pages.elsewhere != nil`. |
| `WorkReviewView.linkedOwner` | **survives** | Keeps compiled-path, active-checkout, and `includes(owner, under: work)` isolation intact. |

Concept review verdict: every survivor has distinct behavior. `ChatPages` is one value where three optionals stood; `Elsewhere` exists because the Chat composer sends a different queue than the card writes, so the card has to say where the note went. The rebind `.onChange` handler proposed earlier is deleted (the queue already clears stale builds on `select`).

Migration-only pieces: none (in-memory Swift UI state only).

## Source of truth & affected surfaces

- **Canonical owner rule:** `WorkTreeProjection.pageOwner(_:asking:)` (`swift/LoopflowMac/Work/WorkCompanionStore.swift:30`) — Workspace's bound Work first, else asking Work (`key.task`). Verified to match `lf page build`'s `resolve_work_stamp` → `explain_context` → `select_execution_work` (`rust/loopflow-execution/src/ops/run.rs:297-316`), which resolves the checkout's bound Work first and falls back to `LF_WORK` only when the checkout is unbound.
- **Canonical queue store:** `ReviewQueues[owner]` (`swift/Loopflow/Models/ReviewComments.swift:158`).
- **Consumers:**
  - **Desktop Chat (`WorkSessionPane.chatActions`, `swift/LoopflowMac/Work/WorkSessionDeckView.swift:703`)** — builds `ChatPages` against `deck.transcripts.reviewQueues[owner]`; sets `elsewhere` iff `owner != key.task`.
  - **Desktop Review (`WorkReviewView.reader`, `swift/LoopflowMac/Work/WorkReviewView.swift:188`)** — already reads `window.deck.transcripts.reviewQueues[owner]` and renders `QueuedNotesLine` when `owner != work`. Unchanged.
  - **Desktop page links (`WorkWindow.openLink`, `swift/LoopflowMac/Work/WorkWindow.swift:367`)** — already routes to `.work(owner)` unless `owner` is inside `companionWork`. Unchanged.
  - **Mobile Chat (`WorkPanelsView` + `SessionChatContainerView`, `swift/LoopflowiOS/WorkPanelsView.swift:563`, `SessionChatContainerView.swift:16`)** — cannot cross-bind (Chat is keyed by `work.id` and reads/opens in that Work's Workspace). Constructor updates to `pages: ChatPages(comments: feed.reviewQueues[work.id], …, elsewhere: nil)`; `MobileReadyView.swift:287` keeps default `pages: nil`. No Mobile behavior changes.
  - **Desktop TUI Insert (`WorkSessionDeckView.swift:536`)** — reads `window.reviewComments(for: selection)` (canvas Work). Out of scope; left untouched (noted in `.lf/scratch/questions.md` §3).
- **Absent & error states:**
  - `files == nil` (no single active checkout on Session's Machine) or `pageOwner(files, asking: key.task) == nil` (unbound Session in unbound Workspace) → `pages == nil`, no card rendered.
  - File unreadable, oversize (`> 256 KiB`), missing `#lf-page` stamp, mismatched stamped `path`, or zero controls (`ReviewPage.read` returns `nil`) → `ChatPageCard` renders bare clickable `path` button; no footer (unverified build).
  - Page rebuilt with new `buildId` → `pages.comments.pageReady(path:buildID:)` clears stale state and items on the single owner queue.
  - Workspace rebinds while Chat stays open → `chatActions` recomputes `pages` on next render and the card writes the new owner's queue. No handler: `ReviewComments.select` already calls `pageReady` (`swift/Loopflow/Models/ReviewPage.swift:129`) and the card reads `savedPageState(path:buildID:)`, so an older build's state is never shown and is cleared on the next pick. Notes already queued stay in the previous owner's queue (same as Review).

## Design

### Behavior by binding

| Session | Workspace | Card choices queue to | Footer under card once a note is queued |
|---|---|---|---|
| T | unbound | T | none (rides this Chat's next message, unchanged) |
| T | U | **U** (was T) | `1 note goes with your next message in <U title>` · **Open** |
| unbound | U | **U** (was: bare path, no choices) | same line · **Open** |
| unbound | unbound | no card | — |

Dropping the `model.review != nil` precondition automatically gives an unbound Session in a bound Workspace inline choices queued to U with the footer (recorded in `.lf/scratch/questions.md` §2). **Open** navigates to `.work(owner)`. **Open full page** is unchanged and now reflects the card's selections immediately.

### Data structure & key changes

1. **`swift/Loopflow/Views/Chat/SessionChatView.swift`** — define `@MainActor public struct ChatPages` (with `public struct Elsewhere` and `public init`s, since `LoopflowMac` and `LoopflowiOS` construct them across module boundaries):
   ```swift
   @MainActor
   public struct ChatPages {
       @MainActor
       public struct Elsewhere {
           public let title: String
           public let open: () -> Void
           public init(title: String, open: @escaping () -> Void) {
               self.title = title
               self.open = open
           }
       }

       public let comments: ReviewComments
       public let read: (String, UInt64) async throws -> TaskFileSnapshot
       public let open: (String) -> Void
       public let elsewhere: Elsewhere?

       public init(
           comments: ReviewComments,
           read: @escaping (String, UInt64) async throws -> TaskFileSnapshot,
           open: @escaping (String) -> Void,
           elsewhere: Elsewhere?
       ) {
           self.comments = comments
           self.read = read
           self.open = open
           self.elsewhere = elsewhere
       }
   }
   ```
   Replace `readPage` / `openPage` on `SessionChatActions` with `let pages: ChatPages?` (init param `pages: ChatPages? = nil`). Simplify `SessionChatView.pageCard` to `actions.pages.map { pages in { ChatPageCard(path: $0, pages: pages) } }`.

2. **`swift/Loopflow/Views/Chat/ChatPageCard.swift`** — replace `comments: ReviewComments?`, `read`, `open` with `let pages: ChatPages`. Inside `if let page = reading`:
   - Read/write `pages.comments`.
   - After the controls `ForEach`, render:
     ```swift
     if let elsewhere = pages.elsewhere {
         QueuedNotesLine(title: "Open", message: {
             QueuedNotesLine.sentence(count: pages.comments.queued(onPage: path), destination: elsewhere.title)
         }, action: elsewhere.open)
     }
     ```
   - In `.task(id: path)`, load via `pages.read` and call `pages.comments.pageReady(path: path, buildID: stamp.buildId)`.

3. **`swift/LoopflowMac/Work/WorkSessionDeckView.swift` (`WorkSessionPane.chatActions`)** — require both `files` and `owner = projection.pageOwner(files, asking: key.task)`:
   ```swift
   let pages: ChatPages? = files.flatMap { files in
       guard let owner = projection.pageOwner(files, asking: key.task) else { return nil }
       let elsewhere: ChatPages.Elsewhere? = owner == key.task ? nil : .init(
           title: projection.title(for: .work(owner)),
           open: { window.navigate(to: .init(place: .work(owner))) }
       )
       return ChatPages(
           comments: deck.transcripts.reviewQueues[owner],
           read: { path, maxBytes in try await query.workspaceFile(files, path: path, maxBytes: maxBytes) },
           open: { path in openLink(.page(path: path, fragment: nil), in: files.workspace) },
           elsewhere: elsewhere
       )
   }
   ```

4. **`swift/LoopflowiOS/SessionChatContainerView.swift` & `WorkPanelsView.swift`** — replace `readPage`/`openPage` with `var pages: ChatPages?`; construct `ChatPages(comments: feed.reviewQueues[work.id], read: …, open: …, elsewhere: nil)` in `WorkPanelsView.chat`.

## Boundaries & security

- Pure in-memory Swift UI queue routing on `@MainActor`; zero SQLite, wire DTO, network, auth, secret, or credential changes.
- Page size cap (`ReviewPage.maxBytes == 256 KiB`), path traversal checks, and stamped-image SHA-256 verification are untouched.
- No `lf security-review` needed.

## Visual Intent

- **Chrome budget.** No new window or pane chrome. One conditional metadata line inside the existing `ChatPageCard`, absent at zero queued notes and absent whenever the Session's Work owns the page. Nothing folded or removed from headers or composer.
- **Hierarchy.** Card order remains `filename + Open full page` › control label (`MetaText`) › options (`Typography.text`) › footer (`MetaText` + quiet **Open** button). Monotonic `Heading > Content > Control/Metadata` holds; the footer reads as consequence below the options. Top-edge alignment (`sidebarFirstControl.minY == topRowStage.minY`) is untouched.
- **Surfaces and themes.** Reuse `QueuedNotesLine` (`MetaText`, `LoopflowButtonStyle(.quiet)`) unchanged; zero added borders, cards, pills, stripes, or tints across all 24 themes.
- **Visual verification.** Render and inspect screenshots via `uv run python scripts/loopflow-dev.py screenshots` across `Loopflow Dark`, `Loopflow Light`, and `Terracotta` for:
  - `work-cross-bound-session-page` (new offscreen scene: Session bound to T, Workspace bound to U, **Two viewers** selected, showing `1 note goes with your next message in <U title>` · **Open**),
  - `work-bound-session-unbound-workspace` (existing scene: must show no footer),
  - `work-unbound-session-brief` (existing scene: unbound Session in bound Workspace now shows inline controls with no footer at 0 notes).

## What goes

Delete / replace in the same PR (do not maintain compatibility shims):

- `SessionChatActions.readPage` and `.openPage` properties and init parameters.
- `SessionChatContainerView.readPage` and `.openPage` stored properties.
- `ChatPageCard.comments: ReviewComments?`, `.read`, `.open`, and `guard let comments` branches.
- `pageFiles` local in `WorkSessionPane.chatActions`.
- Obsolete split / bare-path test assertions:
  - `WorkDesktopNavigationTests.unboundChatOpensAReportedPageWithoutACommentQueue` (line 196) — replace with unbound-Session-in-bound-Workspace inline-choice, U-queue, **Open** footer, and **Open full page** assertions.
  - `WorkDesktopNavigationTests.crossBoundChatOpensTheWorkspaceOwnersPageAndForksOnTheSessionMachine` (line 256) — update to verify unified owner queue (`reviewQueues[owner]` gets the choice, `reviewQueues[task]` stays empty, `pages.elsewhere?.title` matches U, full-page WebKit reader reports the selection) while preserving the fork-on-Session-Machine assertion.
  - `WorkCompanionTests.swift:192-193` (`openPage`/`readPage` checks) — replace with `pages != nil` iff `sessionBound || workspaceBound` and `pages?.elsewhere == nil` iff Session's Work owns the page.
  - `OffscreenSnapshotHarnessTests.swift:579` (`.unboundSessionBrief` expecting bare `CompanionFixture.designPage`) — update `visible:` to `"Two viewers"`.
- `docs/surfaces.md:845-851` sentences `"Choices stay in sync when Chat and Review share the same Work."` and `"An unbound Session shows just a clickable path in a bound Workspace."` — replace with the unified owner-queue rule and footer behavior.

**Exclusions (must survive):** `SessionChatModel.review` for composer and turn-diff notes; `WorkTreeProjection.pageOwner`; Workspace-first link routing; `WorkReviewView.linkedOwner` isolation; TUI **Insert** queue binding.

## Passes

1. **Core unification & Desktop tests (riskiest — proves one page, one queue end-to-end).**
   Add `ChatPages` (+ `Elsewhere`), refactor `ChatPageCard`, `SessionChatActions`, `SessionChatView`, and `WorkSessionPane.chatActions`. Update `WorkDesktopNavigationTests` (cross-bound full-page WebKit round-trip + unbound-Session-in-bound-Workspace) and `WorkCompanionTests` binding matrix. Run focused Desktop tests.
2. **Mobile & harness call sites + design discipline.**
   Refactor `SessionChatContainerView`, `WorkPanelsView`, `SessionChatTests`, and `OffscreenSnapshotHarnessTests.card`. Run iOS `SessionChatTests` and Desktop `DesignDisciplineTests|DesignRatchetTests`.
3. **Screenshots & docs verification.**
   Update `.unboundSessionBrief` and add `work-cross-bound-session-page` in `OffscreenSnapshotHarnessTests`; render and inspect all three scenes across `Loopflow Dark`, `Loopflow Light`, and `Terracotta`; confirm the updated docs match the implemented UI.

## Edited docs

- `docs/surfaces.md` — unified page-owner queue rule and foreign-owner `QueuedNotesLine` footer example for inline `lf page` cards (including cross-bound Sessions and unbound Sessions in bound Workspaces).
- `docs/view-ontology.md` — added other-Work Chat page cards to the Desktop **Queued Review notes** signal slot.

## Verify

```bash
scripts/test_desktop.sh --filter 'WorkDesktopNavigationTests|WorkCompanionTests|ChatPageCardTests'
scripts/test_desktop.sh --filter 'DesignDisciplineTests|DesignRatchetTests'
uv run python scripts/test_ios.py --filter SessionChatTests
uv run python scripts/loopflow-dev.py screenshots
```

Placement: child of LOO-1270, as filed. No follow-up Task is required.

## Evidence (concept review, 2026-12-30)

`lf machine state --json` on both Machines, Sessions with a Workspace: 46 same-Work or both unbound, 1 bound Session in an unbound Workspace (closed), 0 unbound Session in a bound Workspace, 0 cross-bound. A launch in a bound checkout always takes the checkout's Work (`select_execution_work`), so cross-binding needs a rebind after start. Keep the change to the rule plus the footer; add nothing for rarer cases.

## Deferred findings

For `ship-review`. None blocks the outcome.

1. **Two sender rules in one Session pane.** The card will write `reviewQueues[pageOwner]`, but the Chat composer sends `model.review` (the Session's Work) while the Steer composer and TUI **Insert** send `window.reviewComments(for: selection)` (the canvas Work, `WorkSessionDeckView.swift:536`). In a cross-bound Chat the asking Session cannot send the card's answer; from U's Workspace row in TUI it can. Alternative: the Chat's pending reply follows the checkout (questions §1, third option). Separate outcome, about a day; file only if the footer proves a dead end in use.
2. **Owner depends on the asker in an unbound Workspace.** Card asks `pageOwner(files, asking: key.task)`; `WorkReviewView.linkedOwner` asks `pageOwner(files, asking: work)` with the canvas Work. If a canvas for W can host a Chat for a Session bound to a descendant T in an unbound Workspace, the card writes T and the in-canvas full page writes W. Not confirmed reachable. During pass 1, add one assertion to the bound-Session-unbound-Workspace test that the full page reports the card's selection from every canvas the fixture can reach that Chat on, and record the result here.
3. **Footer **Open** always goes to `.work(owner)`,** matching Review's footer; `WorkWindow.openLink` instead stays on the canvas when its Work includes the owner. From U's Workspace row the button leaves a canvas that already sends U's queue. Note only.
