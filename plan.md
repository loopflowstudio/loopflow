# Plan: Replace `claimed_draft_revision` with `claimed_draft_id`

## Outcome & demo

When one seat claims and sends a Chat draft while another seat is offline or quit, the returning seat produces the same sent-draft notice whether or not the Machine server restarted in between:

- Unedited returning seat: clears its local text (keeps local attachments) and shows `This draft was already sent.`
- Locally edited returning seat: keeps the local edits under a fresh `draft_id`, re-saves them, and shows `An earlier version of this draft was already sent.`
- Unsent claim (still held by the other seat, or claimed and manually cleared without sending): relinquishes the draft silently (clears if confirmed, re-IDs if locally edited) with no sent-draft notice.
- Local draft persistence shrinks `confirmedRevision: String?` to `confirmed: Bool` (decoding legacy `confirmedRevision` files cleanly on upgrade).

**Headless acceptance check:**
1. Rust contract, continuity store, and server integration:
   ```bash
   env $(env | grep '^LF_' | cut -d= -f1 | sed 's/^/-u /') cargo test -p loopflow-model --lib contract::tests::continuity < /dev/null && \
   env $(env | grep '^LF_' | cut -d= -f1 | sed 's/^/-u /') cargo test -p loopflow --lib server::continuity:: < /dev/null && \
   env $(env | grep '^LF_' | cut -d= -f1 | sed 's/^/-u /') cargo test -p loopflow --test dto_fixtures --test served_reads session_continuity < /dev/null
   ```
2. Swift contracts, draft file persistence, continuity controller, and relaunch store (without and with server restart):
   ```bash
   scripts/test_desktop.sh --filter "DTOFixtureTests|ServerProtocolTests|ChatDraftFileTests|SessionContinuityControllerTests|SessionTranscriptStoreTests|SessionTranscriptStreamTests|WorkDesktopNavigationTests"
   ```

## Noun inventory

| Noun | Disposition | Role / target |
|---|---|---|
| `SessionContinuity.claimed_draft_revision` / `claimedDraftRevision` | **deleted** | Replaced by `claimed_draft_id` / `claimedDraftId`. |
| `SessionContinuity.claimed_draft_id` / `claimedDraftId` | **survives** (replaces above) | Required-nullable `Option<String>` / `String?` recording the `SessionDraft.id` of the most recent ownership transfer; survives manual clear (`session.draft.set("")`) until idle prune, and clears when `clear_sent_draft` fires for that `id`. |
| `SessionDraft.id` | **survives** | Stable draft identity preserved across claims and used as `steer.send` idempotency key and durable sent-draft fence (`is_steer_admitted`). |
| `SessionDraft.revision` & `expected_draft_revision` | **survives** | Optimistic concurrency token for `session.reading.handoff` when updating a draft inline; no longer persisted or matched for claim detection. |
| `SessionChatModel.confirmedDraftRevision` | **collapsed** | Replaced by `SessionChatModel.isDraftConfirmed: Bool` (and `Submission.isDraftConfirmed: Bool`). Only tracks whether current local composer text matches what the Machine confirmed saving. |
| `SavedChatDraft.confirmedRevision` | **collapsed** | Replaced by `SavedChatDraft.confirmed: Bool`. |
| `SessionContinuityController.reconcileTransfer` two-branch check | **collapsed** | Unified to one draft-ID check: if `model.draftID` is non-nil and this seat is not the current holder (`!(continuity?.draft?.holder.id == seat.id && continuity?.draft?.id == id)`), relinquish when `id == continuity?.claimedDraftId \|\| id == remoteDraft?.id`. |
| `ServerProtocol` / `wire::REVISION` & `MIN_REVISION` | **survives** (46 → 47) | Exact-match protocol revision bump for the required-nullable field rename on `SessionContinuity`. |

**Migration-only pieces:**
- `SavedChatDraft.LegacyCodingKeys` (`case confirmedRevision`) in `ChatDraftFile.swift` — read-only fallback inside `SavedChatDraft.init(from:)` so local draft files written by PR #2303 (`"confirmedRevision": "<rev>"`) decode as `confirmed = true` without triggering an unreadable-draft warning; encoding writes only `confirmed: Bool`. Can be removed once PR #2303 installs have cycled.

## Source of truth & affected surfaces

- **Durable sent-draft truth:** SQLite `creation_receipts` checked via `SqliteStore::is_steer_admitted(draft_id)` on `session.draft.set` and `session.reading.handoff`, returning `Conflict` with `data.reason = "draft_sent"`.
- **Ephemeral continuity truth:** `SessionContinuityStore` in `rust/loopflow/src/server/continuity.rs` (in-memory per Session, 24h idle TTL).
  - `claim`: when `draft.holder.id != seat.id`, sets `state.claimed_draft_id = Some(draft.id.clone())` and assigns a fresh `draft.revision`.
  - `set`: preserves `state.claimed_draft_id` (so claiming then clearing with `""` still signals relinquishment to an offline previous holder without resurrection).
  - `clear_sent_draft(session, key)`: independently clears `state.draft` (and `entry.text`) when `draft.id == key` **and** clears `state.claimed_draft_id` when `claimed_draft_id == Some(key)`. Checking both independently handles the race where the sending seat's `session.draft.set("")` arrives before `steer.send` commits. Once cleared, server state (`draft: None, claimed_draft_id: None`) matches a restarted server, so a returning seat always flushes its old `draft_id`, hits `draft_sent`, and shows the sent-draft notice.
  - `prune`: clears `draft`, `handoff`, and `claimed_draft_id` on idle expiry; `Entry::is_empty()` checks `draft.is_none() && handoff.is_none() && claimed_draft_id.is_none()`.
- **Client claim & send reconciliation (`SessionContinuityController.swift`):**
  - `reconcileTransfer()`: guards `isAvailable`, `saving == nil`, `!isTransferring`, non-empty `model.draft`, and non-nil `model.draftID`. Explicitly skips when this seat is the live holder (`continuity?.draft?.holder.id == seat.id && continuity?.draft?.id == id`) — critical because after claiming `D1`, the new holder shares `draft.id == claimed_draft_id == D1`. Otherwise relinquishes when `id == continuity?.claimedDraftId || id == remoteDraft?.id` (the `remoteDraft?.id` fallback handles a server restart where the claimer reconnected and re-saved `D1` before the previous holder reconnected).
  - `resumePendingWork()`: replaces `shared?.revision != model.confirmedDraftRevision` with `!model.isDraftConfirmed`: `dirty = !model.isDraftConfirmed || shared == nil || shared?.id != model.draftID`.
  - `applySavedDraft`: calls `model?.confirmDraft(reply.draft != nil)`.
  - `claim`: installs `model.restoreDraft(..., id: draft.id, confirmed: true)`.
  - `draftSent`: uses `model.isDraftConfirmed` to select `"This draft was already sent."` vs `"An earlier version of this draft was already sent."`, then calls `relinquishDraft`.
  - `relinquishDraft`: clears text when `model.isDraftConfirmed` is true, keeps text when false, calls `model.restoreDraft(local, id: nil, confirmed: false)`.
- **Affected surfaces & consumers:**
  - Rust contract & server: `rust/loopflow-model/src/contract/session_continuity.rs`, `rust/loopflow-execution/src/machine/wire.rs`, `rust/loopflow/src/server/continuity.rs`, `rust/loopflow/src/server/README.md`.
  - Fixtures & schema: `tests/fixtures/dto/session_continuity.json`, `tests/fixtures/dto/server_schema.json`, `rust/loopflow-execution/tests/fixtures/dto/server/{session_continuity_answer,session_draft_claim_answer,session_draft_set_answer,session_reading_handoff_answer,hello,status,welcome}.json`.
  - Swift contract, persistence & model (shared by Desktop & Mobile; zero SwiftUI view changes): `swift/Loopflow/Models/Contract/SessionContinuityContract.swift`, `swift/Loopflow/Services/ServerProtocol.swift`, `swift/Loopflow/Views/Chat/{ChatDraftFile,SessionChatModel,SessionContinuityController}.swift`.
  - Docs & upgrade note: `docs/server.md`, `docs/surfaces.md`, `release/unreleased/claimed-draft-id.md`.
- **Absent / error states:**
  - Wire `claimed_draft_id` is required-nullable (`null` allowed, missing key fails decoding in both Rust and Swift).
  - Protocol mismatch (`< 47`) fails handshake with `incompatible` rather than silently dropping the field.
  - Local `SavedChatDraft` with `id == nil` and `confirmed == true` (or legacy non-nil `confirmedRevision`) fails validation and surfaces the existing unreadable-draft Retry warning without overwriting disk.

## Boundaries & security

- No SQLite migrations, no auth/credential/outbound-data changes, and no new trust boundaries (`lf security-review` not needed).
- Draft text never leaves RAM on the server (stays out of `SessionContinuity`, broadcasts, logs, SQLite, and journal); `claimed_draft_id` carries only the opaque 1–128 byte draft ID already present on `SessionDraft.id`.
- `MAX_DRAFT_BYTES` (64 KiB), `MAX_SESSIONS` (1,024), `IDLE_TTL` (24h), and iOS `.completeFileProtection` + backup exclusion are unchanged.
- Edge case to verify: if Seat B claims `D1`, sends `D1` (clearing `claimed_draft_id`), and immediately starts a new draft `D2` before offline Seat A reconnects, Seat A sees `remoteDraft = D2` and holds its local text until `D2` clears (or Seat A tries to send/claim) — matching the post-restart behavior already shipped in PR #2303.

## What goes

- `SessionContinuity.claimed_draft_revision` (Rust) and `SessionContinuity.claimedDraftRevision` (Swift), plus all references in fixtures, schema, tests, and docs.
- `SessionChatModel.confirmedDraftRevision`, `SessionChatModel.Submission.confirmedRevision`, `SavedChatDraft.confirmedRevision` (stored property and encoder output; legacy decode key only kept for on-disk upgrade safety).
- `revision: String?` parameters on `SessionChatModel.restoreDraft` and `SessionChatModel.confirmDraft` (replaced by `confirmed: Bool`).
- Outdated wording in `docs/surfaces.md` implying `This draft was already sent.` only appears if the server restarted.
- **Exclusions:** No SwiftUI view or layout changes; `SessionDraft.revision` and `expected_draft_revision` on `session.reading.handoff` stay intact; no SQLite schema changes.

## Passes

### Pass 1: Rust wire contract, continuity store, protocol rev 47, fixtures & schema
- Rename `SessionContinuity.claimed_draft_revision` → `claimed_draft_id` in `rust/loopflow-model/src/contract/session_continuity.rs`.
- Update `rust/loopflow/src/server/continuity.rs`:
  - `claim` sets `state.claimed_draft_id = Some(draft.id.clone())`.
  - `clear_sent_draft` clears both `state.draft` (if `draft.id == key`) and `state.claimed_draft_id` (if `claimed_draft_id == Some(key)`), independently so `set("")` arriving before `steer.send` still clears the claim marker.
  - `is_empty`, `empty`, and `prune` use `claimed_draft_id`.
- Bump `REVISION` / `MIN_REVISION` 46 → 47 in `rust/loopflow-execution/src/machine/wire.rs`.
- Update server/contract fixtures (`session_continuity*.json`, `session_draft_*_answer.json`, `session_reading_handoff_answer.json`, `hello/status/welcome.json`) and regenerate `tests/fixtures/dto/server_schema.json` with `cargo run -p loopflow --bin lf -- server describe --json > tests/fixtures/dto/server_schema.json`.
- Update and expand Rust tests:
  - `continuity.rs` unit tests: verify `claimed_draft_id` outlasts manual `set("")` until idle prune; verify `clear_sent_draft` clears both `draft` and `claimed_draft_id` (both when `draft` is present and when `set("")` already cleared `draft`), while ignoring unrelated keys.
  - `dto_fixtures.rs` and `served_reads.rs`: verify `claimed_draft_id` on claim, preservation on manual clear, clearing on `steer.send`, and `draft_sent` conflict both before and after server restart.
- Run focused Rust tests to prove Pass 1 green.

### Pass 2: Swift contract, boolean confirmation, unified claim reconciliation, tests & docs
- Update `swift/Loopflow/Models/Contract/SessionContinuityContract.swift` (`claimedDraftId` / `"claimed_draft_id"`) and `swift/Loopflow/Services/ServerProtocol.swift` (`revision` / `minRevision` 46 → 47).
- Update `swift/Loopflow/Views/Chat/ChatDraftFile.swift`:
  - Replace `SavedChatDraft.confirmedRevision: String?` with `confirmed = false`, adding backward-compatible decode from legacy `confirmedRevision` and updating the missing-ID validation guard.
- Update `swift/Loopflow/Views/Chat/SessionChatModel.swift`:
  - Replace `confirmedDraftRevision: String?` and `Submission.confirmedRevision: String?` with `isDraftConfirmed: Bool`.
  - Update `restoreDraft(_:id:confirmed:)` (ensuring `isDraftConfirmed = !value.text.isEmpty && confirmed`), `confirmDraft(_:)`, `savedDraft`, `submit`, `dismiss`, and `toggleStash`.
- Update `swift/Loopflow/Views/Chat/SessionContinuityController.swift`:
  - Unify `reconcileTransfer()` with the holder guard (`!(continuity?.draft?.holder.id == seat.id && continuity?.draft?.id == id)`) and `id == continuity?.claimedDraftId || id == remoteDraft?.id`.
  - Update `resumePendingWork()`, `applySavedDraft()`, `claim()`, `draftSent()`, and `relinquishDraft()` to use `isDraftConfirmed`.
- Update and expand Swift tests:
  - `DTOFixtureTests.swift`, `ServerProtocolTests.swift`, `SessionTranscriptStreamTests.swift`, `TaskFeedTests.swift`, `OffscreenSnapshotHarnessTests.swift`, `WorkDesktopNavigationTests.swift`.
  - `ChatDraftFileTests.swift`: add encode check (`confirmed` bool, no `confirmedRevision`), legacy `confirmedRevision` decode migration test, and missing-ID validation test.
  - `SessionContinuityControllerTests.swift`: update `ContinuityMachine` (`claimed_draft_id`, `clearSentDraft`); test claim+send with `(restarted: [false, true], editedWhileAway: [false, true])` producing identical sent-draft notices; test claim+manual-clear (silent relinquishment, no notice); test claimer keeps its newly claimed draft (and claim-back); test post-restart claimer-reconnects-first fallback via `remoteDraft.id`.
  - `SessionTranscriptStoreTests.swift`: parameterize `relaunchAfterPhoneSendAndServerRestartKeepsOnlyLocalChanges` over `(restarted: [false, true], edited: [false, true])`.
- Update `rust/loopflow/src/server/README.md`, `docs/server.md`, `docs/surfaces.md`, and add `release/unreleased/claimed-draft-id.md`.
- Run focused Swift desktop tests (`scripts/test_desktop.sh --filter ...`) and `uv run python scripts/check_swift_multiplatform_boundaries.py`.
