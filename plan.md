# Serve completion preview and typed open-children refusal from Machine — 84e1cb

Follow-up to 4277f9 (PR #2487). One indivisible PR on the `desktop` flow: protocol revision moves from 66 to 67, so Rust wire types, SQLite/ops logic, Swift models/transports/UI, fixtures, schema, docs, and release note land together.

## Outcome & demo

Completing one or more Works on Desktop asks the Machine first (`work.completion`) instead of re-deriving open children, rehome destinations, batch inheritance, or freshness from Desktop's local `WorkTreeProjection`.

- **Fresh or stale tree:** clicking **Complete** fetches the Machine's preview. Empty `parents` completes directly; otherwise `CompleteChildrenSheet` opens from the Machine's answer, including children filed from another terminal while Desktop's feed was stale.
- **Finish Children:** when every unselected open descendant across the selected parents has a merged PR (`all_merged == true`), the sheet's default accent action is **Finish Children** beside neutral **Move Children to …**, with no red button and one consequence line: “Every open child’s PR has merged. Finishing marks them done.”
- **Typed refusal recovery:** `work.complete` carries what the person saw (`seen`). If an unseen child is open when the write runs (filed while the sheet was open, added during GitHub PR reconciliation, or a selected child that failed), the Machine writes nothing and refuses with `conflict` + `data: {"reason": "open_children"}`. Desktop catches that code and reopens `CompleteChildrenSheet` from a fresh preview instead of posting a CLI refusal Notice.
- **Preview failure:** if the Machine is unreachable for `work.completion`, Desktop posts a Notice, writes nothing, and keeps the selection.

**Headless acceptance check (demo):**
In `LiveWorkTransportTests` against a live local `lf` (`LOOPFLOW_TEST_LF`):
1. Create ancestor → parent → child; create a second child behind Desktop's back (before/outside Desktop's observed state) and run `window.triage(.complete, works: [parent])` → `window.completing` opens listing both children (no CLI refusal Notice).
2. With `window.completing` open, file a third child via `lf work create` and answer `.abandon` → Machine refuses with `conflict { reason: "open_children" }`, nothing is written (parent and all three children stay open), and `window.completing` reopens listing all three children.
3. Merge all open children's PRs (unit/storage + `WorkFixtureTransport` + snapshot scene `complete-children-finish`) → preview returns `all_merged == true` and the sheet presents **Finish Children** as the accent default.

## Noun inventory

| Noun | Disposition | Reason / replacement |
|---|---|---|
| `WorkTreeProjection.openChildren(of:excluding:)` | **deleted** | Replaced by Machine `work.completion`. |
| `WorkTreeProjection.rehomeDestination(of:excluding:)` | **deleted** | Replaced by `CompletionParent.destination`. |
| `WorkWindow.childQuestion(for:completed:)` | **deleted** | Replaced by `transport.completionPreview(_:)`. |
| `ChildQuestion.shown`, `.parents`, `.moveButtonTitle`, `.endsGrandchildren` (stored fields) | **collapsed** | Derived directly from `ChildQuestion.preview: CompletionPreview`. |
| `WorkWindow.applyTriage` `rehomedInto` & `shown.isSuperset` guard | **deleted** | Replaced by Machine-checked `ChildChoice.seen` and `ServerError.openChildren`. |
| `WorkTreeProjection.hasOpenChildren(_:)`, `children(of:)` | **survives** | Still drive sidebar disclosure arrows and detail view. |
| `WorkStore.canApply(_:to:)`, `TaskChildPolicy.question`, Reopen Notice, ⌘Z undo | **survives** | Still govern button eligibility, question wording, and undo/reopen UX. |
| `CompletionPreview`, `CompletionParent` (`loopflow_model::contract::work` + Swift `WorkContract.swift`) | **survives** (new) | Canonical wire DTO for `work.completion`: `parents`, `descendants`, `all_merged`, `open_grandchildren`. |
| `ChildPolicy` (`loopflow_storage::sqlite::children` + Swift `TaskChildPolicy`) | **survives** | Unchanged policy vocabulary (`rehome`, `abandon`) shared by CLI `--children`, Desktop, and iOS. |
| `ChildChoice` (`loopflow_storage::sqlite::children`, beside `ChildPolicy`; Swift `TaskChildChoice`, beside `TaskChildPolicy`) | **survives** (new) | Wire body for `work.complete.children`: `{ policy, seen: WorkId[] \| null }`. One definition: `complete_task_now` takes it and `write.rs` references it, as it references `ChildPolicy` today. |
| `CompletionPreview.descendants` / `ChildChoice.seen` | **survives** as two names | Same IDs in two roles: what the Machine says a choice would touch, and what the caller attests it showed. |
| `CompletionPreview.open_grandchildren` | **survives** | Equals `descendants.len() > Σ parents[].children.len()`, but deleting it moves that comparison into Swift. |
| `StoreError::OpenChildren(String)` | **survives** (new) | Distinguishes atomic open-children / unseen-descendant refusal inside `complete_task_now` from generic `InvalidData` so `completion_error` emits `data: {"reason": "open_children"}` even on a PR-reconcile race. |
| `ServerError.openChildren` (Swift) | **survives** (new) | Typed predicate `code == .conflict && data["reason"] == .string("open_children")`. |
| `WorkCompleteReceipt` / `(revisions: Revisions?, settledChildren: Bool)` | **collapsed** | `LiveWorkTransport.completeWork` decodes `TaskCompleted.children` emptiness directly; no new server field needed. |

**Migration-only pieces:** none (no SQLite schema migration; protocol revision 66 → 67 requires exact client/server match as in prior revisions).

## Source of truth & affected surfaces

**Canonical source of truth:** the serving Machine's SQLite store (`SqliteStore`), using the exact same open-child predicate (`open_task_children_where` / `task_open_sql`), rehome walk (`rehome_destination_in`), and merged-PR predicate (`OpenDescendant::merged()`, i.e. `pr.phase() == PrPhase::Merged`) across preview and settlement.

### Machine read: `work.completion`

- **Catalog (`rust/loopflow/src/server/catalog.rs`):** `answer("work.completion")` (`Effect::Read`, `subscribable: false`, `Callers::CLIENT`, `Audience::Public`, `Replay::Body`, `PeerContext::Resident`, `Runs::Here`).
- **Wire request (`rust/loopflow/src/lf/commands/read.rs`):** `Read::WorkCompletion { work_ids: Vec<WorkId> }` (no `machine` field, matching `Runs::Here`; `Read::argv()` returns `None` like `work.proof`).
- **Wire response (`rust/loopflow-model/src/contract/work.rs`):**
  ```rust
  #[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
  #[serde(deny_unknown_fields)]
  pub struct CompletionPreview {
      /// Selected open Tasks with unselected open direct children, in deduplicated request order.
      pub parents: Vec<CompletionParent>,
      /// Every unselected open descendant that settling `parents` would touch (returned as `seen`).
      pub descendants: Vec<WorkId>,
      /// True iff `descendants` is non-empty and every one has a merged PR.
      pub all_merged: bool,
      /// True iff some shown direct child has unselected open children of its own.
      pub open_grandchildren: bool,
  }

  #[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
  #[serde(deny_unknown_fields)]
  pub struct CompletionParent {
      pub work: Work,
      pub children: Vec<Work>,
      #[serde(deserialize_with = "Option::deserialize")]
      pub destination: Option<Work>, // null: top level
  }
  ```
- **Storage (`sqlite/children.rs` + `sqlite/work_detail.rs`):**
  - `SqliteStore::completion_preview(&self, work_ids: &[WorkId]) -> StoreResult<CompletionPreview>` inside one read `savepoint()`.
  - Deduplicates `work_ids` preserving request order; builds `selected: HashSet<WorkId>`.
  - Skips unknown, ended, repository (`id = sync_channel`), and `personal_root` IDs (the write reports invalid/ended targets).
  - Reuses `open_descendants_in`: walks each selected parent's open children, **pruning any node in `selected`** (so selecting `[parent, grandchild]` does not include `grandchild` in `descendants`, `all_merged`, or `open_grandchildren`; if `grandchild` fails at write time, it stays open, is absent from `seen`, and triggers the typed refusal on `parent`).
  - `rehome_destination_in(conn, parent, skipping: &HashSet<WorkId>)` skips both closed ancestors and ancestors in `selected` (stopping before the repository row).
  - Projects all referenced `WorkId`s (`parents`, shown `children`, non-null `destination`s) in one batched call to `work_detail::works_by_ids(&tx, &ids)` so `Work` payloads match `work.ls` / `work.show` identically.
  - Lifts `OpenDescendant::merged(&self) -> bool` (`self.pr.as_ref().is_some_and(|pr| pr.phase() == PrPhase::Merged)`) and reuses it in `complete_children`, `live_abandon_refusal`, and `completion_preview`.
  - Absent registry (`ops::work::completion_preview`): returns empty `CompletionPreview` (`parents: []`, `descendants: []`, `all_merged: false`, `open_grandchildren: false`), matching `ops::work::tree_in`.

### Machine write: `work.complete` & typed refusal

- **Wire request (`ChildChoice` defined in `loopflow_storage::sqlite::children`; `Write::WorkComplete` in `rust/loopflow/src/lf/commands/write.rs`):**
  ```rust
  #[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
  #[serde(deny_unknown_fields)]
  pub struct ChildChoice {
      pub policy: ChildPolicy,
      /// Descendants the caller showed; `null` answers for whatever is open (CLI / iPhone).
      #[serde(deserialize_with = "Option::deserialize")]
      pub seen: Option<Vec<WorkId>>,
  }

  WorkComplete {
      work_id: WorkId,
      #[serde(deserialize_with = "Option::deserialize")]
      children: Option<ChildChoice>,
  }
  ```
- **Refusal rules (`ops/task.rs` + `sqlite/children.rs::complete_task_now`):**
  - Refuses with `ErrorCode::Conflict` and `data: {"reason": "open_children"}`, writing nothing, when:
    1. Open children exist and `children` is `None` (sentence unchanged so CLI output is unchanged).
    2. `children` has `seen: Some(seen)` and any open child the policy would touch is absent from `seen`: direct open children for `ChildPolicy::Rehome`, all open descendants for `ChildPolicy::Abandon`. Sentence: “{label} has open children that were not shown. Look again and choose.” (never the `--children` hint: this caller already passed a choice).
  - Checked **both** before GitHub PR reconciliation in `task_complete` (avoids network work when already stale) **and atomically inside `complete_task_now`'s `TransactionBehavior::Immediate`** (closes TOCTOU races during PR reconciliation, returning `StoreError::OpenChildren`, which `completion_error` maps to the typed `conflict { reason: "open_children" }`).
  - Leaf rule: `if open > 0 || children.is_some()` becomes `if open > 0`, so a leaf with an unmerged PR still queues its wait-for-merge request even when Desktop sends a batch `ChildChoice`.
  - `task_abandon` (`ops/task/lifecycle.rs`) shares the same `open_children_error` helper and automatically emits `conflict { reason: "open_children" }`.

### Affected consumers & sibling surfaces

| Surface | Behavior after change | Error / absent state |
|---|---|---|
| **Desktop sidebar triage** (`WorkWindow.triage(.complete, ...)`) | Sets `triaging = true`, calls `transport.completionPreview(completable)`. Empty `parents` → `applyTriage(answer: nil)`. Non-empty → opens `CompleteChildrenSheet`. Sends `TaskChildChoice(policy, seen: preview.descendants)` on every Work in `works.reversed()`. Captures `store.projection.work(id)` before `await completeWork` so `settledChildren == true` always builds the Reopen Notice even if the open-only feed drops `work`. | Preview error → posts Notice, writes nothing, keeps selection. `ServerError.openChildren` → appends `(id, error)` to `unanswered`; after loop, re-previews `unanswered.reversed()` only (never the original selection: a selected child that failed must stop being pruned so it is listed) to reopen sheet (if re-preview fails or returns empty `parents`, posts the saved refusal/error as a Notice). |
| **Desktop Review — Open merged** (`WorkReview` inline Complete) | Calls the same `window.triage(.complete, works: [item.workId])`; gets Machine preview, Finish Children, and stale-tree reopen automatically. | Same as sidebar triage. |
| **Desktop `CompleteChildrenSheet`** | Reads `question.preview`: question count from `parents.flatMap(\.children).count`, grandchild line from `preview.openGrandchildren`, move label from distinct `parents.map(\.destination)`. When `preview.allMerged`: Cancel (neutral) · Move Children to … (neutral) · **Finish Children** (accent, defaultAction, sends `.abandon`) + single `MetaText`: “Every open child’s PR has merged. Finishing marks them done.” | Never shown with empty `parents`. |
| **Loopflow Mobile (iOS)** (`WorkListView.swift`, `MobileDeckView.swift`, `PendingChanges.swift`) | Updated to pass `TaskChildChoice(policy: policy, seen: nil)` in `.workComplete(work:children:)`. Existing confirmation dialog and UX unchanged (follow-up task for Mobile preview + reopen). | Same as today; `PendingChanges` still treats `workComplete` identically. |
| **CLI (`lf work complete`)** (`lf/commands/mutation.rs`) | Passes `children.map(ChildChoice::any)` (`seen: None`). Flags (`--children rehome|abandon`), text output, and JSON `TaskCompleted` shape unchanged; leaf with `--children` + unmerged PR now queues wait-for-merge consistently. | Unchanged refusal text (plus `open_children` data when served). |
| **Server protocol & docs** | Revision 66 → 67 (`machine/wire.rs`, `ServerProtocol.swift`, `docs/server.md`), `docs/surfaces.md` restores **Finish Children** and stale-tree reopen behavior, `release/unreleased/protocol-67-completion-preview.md` documents the revision bump. | Older client/server gets `incompatible` at handshake. |

## Visual Intent

- **Chrome budget.** Zero new chrome. Same `CompleteChildrenSheet`, same `480 pt` `SheetSurface.formWidth`, same three-button footer; the Finish variant swaps the destructive button out for **Finish Children** rather than adding a fourth control.
- **Hierarchy.** `Typography.lede` question dominates, child names are `Typography.text` content (grouped under `Typography.textStrong` parent titles in multi-parent batches), consequence lines recede as `MetaText`. In the Finish variant, the single `MetaText` replaces both abandon consequence lines.
- **Surfaces and themes.** Composes strictly from `SheetSurface`, `LoopflowButtonStyle()` / `.destructive` / one `.accent`, and `MetaText`. In the Finish variant, **Finish Children** takes the sole `.accent` and **Move Children to …** steps down to `.neutral`. No green ink for “merged”, no pills/badges, no PR numbers on child rows.
- **Visual verification.** Keep `complete-children` and `complete-children-batch`; add `complete-children-finish` (1 parent, 2 merged children, `("sheet", 480, 200)`) to `OffscreenSnapshotHarnessTests.Surface.all`, driven by `WorkFixtureTransport`'s `completionPreview` with merged children marked on the fixture. Render via `uv run python scripts/loopflow-dev.py screenshots` and inspect all three scenes directly across `Loopflow Dark`, `Loopflow Light`, and `Terracotta`.

## Boundaries & security

- **Latency & scale.** One local SQLite read savepoint per Desktop Complete batch before writing, bounded by the selection's open subtrees and one batched `works_by_ids` lookup. `triaging = true` blocks concurrent double-clicks while the preview is in flight.
- **Authority & freshness.** `all_merged` reflects the Machine's recorded PR phase — the exact same fact `complete_children` settles on. `work.completion` never calls GitHub and does not claim freshness beyond the store; `seen` closes the preview-to-write race atomically inside `complete_task_now`.
- **Recovery.** Refused writes touch zero rows and return `conflict { reason: "open_children" }`. On a mixed batch where some leaves completed before a parent was refused, the completed leaves stay completed (and remain ⌘Z undoable) while the refused parents reopen the sheet.
- **Security review.** Not needed: no auth, credential forwarding, outbound data, or untrusted input paths change; `work.completion` reads planning rows already exposed by `work.ls`, and `seen` only tightens write preconditions.

## What goes

- **Swift symbols deleted:**
  - `WorkTreeProjection.openChildren(of:excluding:)` and `WorkTreeProjection.rehomeDestination(of:excluding:)` in `swift/LoopflowMac/Work/WorkTreeProjection.swift`.
  - `WorkWindow.childQuestion(for:completed:)`, stored `ChildQuestion.shown` / `.parents` / `.moveButtonTitle` / `.endsGrandchildren`, `rehomedInto`, and the `shown.isSuperset` guard in `swift/LoopflowMac/Work/WorkWindow.swift`.
- **Tests removed / replaced:**
  - `WorkDesktopNavigationTests` assertions pinning local `WorkTreeProjection` preflight math (`openChildren` / `rehomeDestination` / `rehomedInto` simulation) — their scenarios move to Rust unit tests on `SqliteStore::completion_preview` and Swift tests exercising Machine preview + `ServerError.openChildren` reopen.
- **Exclusions (separate follow-ups, not this Task):**
  - iOS adopting `work.completion` and reopening its dialog on `ServerError.openChildren`.
  - Desktop **Abandon Work** prompting with a sheet on `ServerError.openChildren`.

## Passes

1. **Rust write contract & atomic `seen` check (riskiest first).**
   - Add `ChildChoice` (`seen: Option<Vec<WorkId>>`), `OpenDescendant::merged()`, and `StoreError::OpenChildren(String)` in `loopflow-storage/src/sqlite/children.rs` and `error.rs`.
   - Enforce `seen` in both `task_complete` preflight and `complete_task_now`'s `Immediate` write transaction; drop `|| children.is_some()` on the leaf merge-wait branch; emit `conflict { reason: "open_children" }` from one shared helper used by `task_complete` and `task_abandon`.
   - Update `Write::WorkComplete`, bump `REVISION`/`MIN_REVISION` 66 → 67, add `work_complete_children.json` and `error_open_children.json`, and run `ops::task::` and `sqlite::children::` tests (including unseen direct child under `rehome`, unseen grandchild under `abandon` only, race inside `complete_task_now`, and leaf with choice queuing wait-for-merge).
2. **Rust read `work.completion` & schema.**
   - Add `CompletionPreview` and `CompletionParent` to `loopflow-model/src/contract/work.rs`.
   - Add `work_detail::works_by_ids` and `SqliteStore::completion_preview` (with `rehome_destination_in(..., skipping)`, selected-node pruning, dedup, non-Task skipping, `all_merged` false on empty).
   - Wire `ops::work::completion_preview`, `Read::WorkCompletion`, `catalog::answer("work.completion")`, `served_reads.rs` exhaustive match, fixtures `work_completion.json` & `work_completion_answer.json`, and regenerate `tests/fixtures/dto/server_schema.json`.
   - Verify `sqlite::children::`, `server::schema::`, and `served_reads` tests.
3. **Swift wire, transports & iOS compilation.**
   - Bump `ServerProtocol.revision`/`minRevision` 66 → 67; add `ServerError.openChildren`, `CompletionPreview`/`CompletionParent` (with strict `contractFields`), `TaskChildChoice`, `ServedRead.workCompletion`, and updated `ServedWrite.workComplete`.
   - Update `WorkTransport` (`completionPreview(_:)`, `completeWork(_:children:) -> (revisions: Revisions?, settledChildren: Bool)`), `LiveWorkTransport`, `WorkFixtureTransport` (with `seen` enforcement + `setMerged` helper), iOS call sites (`WorkListView.swift`, `PendingChangesTests.swift`), and `ServerProtocolTests` round-trips for all new/updated fixtures.
4. **Desktop `WorkWindow`, `CompleteChildrenSheet` (Finish variant), deletions, live tests, snapshots & docs.**
   - Rewrite `WorkWindow.triage(.complete, ...)` and `applyTriage` around `completionPreview` and `ServerError.openChildren`; delete `WorkTreeProjection.openChildren` / `rehomeDestination` and `WorkWindow`'s local mirrors.
   - Update `CompleteChildrenSheet` to read `question.preview` and render the **Finish Children** variant when `preview.allMerged`.
   - Update `WorkDesktopNavigationTests`, `WorkReviewTests`, and `LiveWorkTransportTests` (adding the live stale-tree preview + unseen-child refusal reopen test); add `complete-children-finish` scene to `OffscreenSnapshotHarnessTests`.
   - Update `docs/surfaces.md`, `docs/server.md`, and add `release/unreleased/protocol-67-completion-preview.md`.
   - Run `DesignDisciplineTests|DesignRatchetTests`, `WorkDesktopNavigationTests|ServerProtocolTests|WorkReviewTests`, `LiveWorkTransportTests/completeParent`, and `uv run python scripts/loopflow-dev.py screenshots`, then inspect all three sheet scenes across Loopflow Dark, Loopflow Light, and Terracotta.

## Deliberate constraints

- **The selection is a concept in the read, not the write.** `work.completion` takes the whole selection; `work.complete` takes one Work and Desktop orders the writes child-first. `seen`, checked inside the write transaction, is what makes this safe: a wrong order or a stale answer is refused with `open_children` and nothing is written. Known cost: for [A, P] with P → C under Move, C is moved to A and then to A's destination, queuing two tracker parent changes; if A's write then fails, C stays under A, still open. Desktop keeps exactly three rules: write order, the same `seen` for every Work, and `TaskCompleted.children` emptiness choosing ⌘Z or the Reopen Notice.
- **Leaf rule (questions.md #1) is taken.** A choice on a Work with no open children is ignored, so an unmerged leaf queues its wait-for-merge with or without `--children`. A queued request still never settles children (`complete_task` → `WaitingForChildren`).

## Deferred findings

For `ship-review`. None blocks the outcome.

- **Batch write owned by the Machine** (`work.complete { work_ids, children }`): removes Desktop's loop, the double move, and the shared-`seen` rule; needs a partial-failure contract across per-Work PR reconciliation, a new `TaskCompleted` shape, and an undo story. Separate outcome, about a week. File when a second client completes several Works at once or the double tracker move shows in a real history.
- **Parent with open children and an unmerged PR** gets the sheet, then a PR refusal. Present at `HEAD`. `work.completion` could carry a per-parent refusal sentence from the recorded PR phase. Separate outcome, small.
- **Finish Children sends `abandon`** (questions.md #3): `seen` fences which children, not their PR phase. Renaming the policy touches the public `--children` flag.
- **`seen` does not fence the destination**: an ancestor completed elsewhere between preview and click lands children one level higher than the button said; they stay open.
- **Considered, not taken:** no read at all, with the refusal carrying the preview. For a batch it writes leaves before asking (Cancel stops cancelling) and names a selected, still-open ancestor as the destination.

## Docs written

- `docs/surfaces.md` — Desktop **Complete** Machine preview (`work.completion`), **Finish Children** default when every open descendant's PR has merged, and `open_children` refusal reopening the sheet.
- `docs/server.md` — protocol revision 67, `work.completion` and updated `work.complete` operations, and **Previewing and settling open children** request/response/refusal contract.
- `release/unreleased/protocol-67-completion-preview.md` — protocol 67 upgrade note.

