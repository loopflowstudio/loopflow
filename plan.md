# Machine-owned completion preview and open-children refusal — 84e1cb

Follow-up to 4277f9 (PR #2487). Indivisible change, one PR, `desktop` flow: the wire shape of `work.complete` changes, so Rust, Swift, fixtures, and the protocol revision move together.

## Problem

Desktop decides what completing a parent will ask by re-deriving the Machine's rules from its own tree: which children are open, where rehome sends them, which ancestor inherits a rehomed grandchild mid-batch, and whether the children on screen still match. That copy is wrong whenever the tree is stale:

- A child filed from another terminal after Desktop's last reload: Desktop sends no policy, and the Notice shows a CLI sentence (`… pass --children rehome or --children abandon`).
- Desktop cannot know whether every descendant's PR merged, so **Complete & Finish Children** was dropped from `docs/surfaces.md` rather than guessed.

## Experience

Nothing changes when the tree is fresh, except one new variant of the sheet.

- **Complete** on a selection asks the Machine first. No open children outside the selection: it completes as today. Otherwise the same sheet opens, filled from the Machine's answer.
- When every open descendant's PR has merged, the sheet's default is **Finish Children** with **Move Children to …** beside it, and no red button: nothing would be abandoned.
- If the Machine finds open children the answer did not cover (new child, a selected child that failed, or a tree Desktop never saw), the sheet reopens with the current children. The CLI sentence never reaches a Notice for this case.
- The Machine unreachable for the preview: a Notice, nothing written, selection kept.

## Design

One rule replaces Desktop's four mirrors: **the Machine says what will be asked, and the write says what the person saw.**

### Read: `work.completion`

`{ "kind": "work.completion", "work_ids": [WorkId] }`, runs on the receiving Machine like `work.complete`. No `lf` argv.

```rust
// loopflow_model::contract::work — wire types, deny_unknown_fields, no defaults
pub struct CompletionPreview {
    /// Selected Works with open children outside the selection, in request order.
    pub parents: Vec<CompletionParent>,
    /// Every open descendant the answer would settle. The write returns it as `seen`.
    pub descendants: Vec<WorkId>,
    /// Every one of those has a merged PR: abandoning only marks them done.
    pub all_merged: bool,
    /// Some shown child has open children of its own.
    pub open_grandchildren: bool,
}
pub struct CompletionParent {
    pub work: Work,
    pub children: Vec<Work>,               // direct, open, not selected
    #[serde(deserialize_with = "Option::deserialize")]
    pub destination: Option<Work>,         // null: top level
}
```

Storage: `SqliteStore::completion_preview(&[WorkId])` in `sqlite/children.rs`, inside a read snapshot. It reuses `open_descendants_in`; `rehome_destination_in` gains a `skipping: &HashSet<WorkId>` so a selected ancestor is not a destination. Selected IDs that are ended or unknown are skipped — the write reports them. `merged` is the one expression `complete_children` and `live_abandon_refusal` already use (`pr.phase() == PrPhase::Merged`); lift it to `OpenDescendant::merged()` so preview and settlement cannot disagree. A merged child still abandons its unmerged children, so `all_merged` covers the whole subtree.

### Write: `work.complete` carries the answer

```rust
pub struct ChildChoice {
    pub policy: ChildPolicy,
    /// The descendants the person was shown; null answers for whatever is open (`lf work complete --children`).
    #[serde(deserialize_with = "Option::deserialize")]
    pub seen: Option<Vec<WorkId>>,
}
WorkComplete { work_id: WorkId, children: Option<ChildChoice> }
```

`task_complete` (`ops/task.rs`) refuses, writing nothing, when:

1. open children exist and `children` is null (today's refusal), or
2. `seen` is present and something the policy would touch is not in it — direct open children for `rehome`, every open descendant for `abandon`.

Both are `conflict` with `data: {"reason": "open_children"}`; the sentence for case 1 is unchanged, so the CLI prints what it prints now. `refused()` grows the typed variant in one place, so `task_abandon` gets the code too.

A choice on a Work with no open children is ignored: `if open > 0 || children.is_some()` becomes `if open > 0`, so a leaf keeps its wait-for-merge request (see questions 1).

Protocol revision 66 → 67 (`machine/wire.rs`, `ServerProtocol.swift`, `docs/server.md`).

### Swift

```swift
// Loopflow
struct CompletionPreview / CompletionParent: Decodable           // Models, mirrors above
struct TaskChildren { let policy: TaskChildPolicy; let seen: [WorkId]? }
case workCompletion(works: [WorkId])                             // ServedRead
case workComplete(work: WorkId, children: TaskChildren?)         // ServedWrite
extension ServerError { var openChildren: Bool }                 // conflict + reason == "open_children"
// WorkTransport
func completionPreview(_ works: [WorkId]) async throws -> CompletionPreview
func completeWork(_ work: WorkId, children: TaskChildren?) async throws -> (revisions: Revisions?, settledChildren: Bool)
```

`settledChildren` is the answer's `children` array being non-empty: what the Machine did, not what Desktop predicted.

`WorkWindow`:

```swift
struct ChildQuestion { let id = UUID(); let works: [WorkId]; let preview: CompletionPreview }
func triage(.complete, works):   preview = try await transport.completionPreview(completable works)
                                 parents empty → applyTriage(answer: nil); else completing = question
func answer(question, policy):   applyTriage(works, answer: TaskChildren(policy, seen: preview.descendants))
applyTriage loop, per Work, children first:
    do    { r = try await completeWork(id, children: answer)
            r.settledChildren ? parents.append(work) : undoable.append(id) }
    catch where (error as? ServerError)?.openChildren == true { unanswered.append(id) }
after:    unanswered non-empty → preview(unanswered) → sheet; a preview with no parents posts the refusal as a Notice
```

The answer rides on every Work in the batch. An ancestor that inherits a rehomed grandchild passes because that grandchild is in `seen`; a parent whose selected child failed refuses because the child is not. `rehomedInto`, `shown`, `excluding`, and the pre-write destination lookup have nothing left to do.

`CompleteChildrenSheet` reads `question.preview`: count from `parents.flatMap(\.children)`, grandchild line from `open_grandchildren`, move label from the distinct `destination`s (label formatting stays in Swift). With `all_merged`: buttons are Cancel · Move Children to … · **Finish Children** (accent, default action, sends `.abandon`); one `MetaText`: “Every open child’s PR has merged. Finishing marks them done.”

iPhone compiles against the new shape and sends `seen: nil`; its dialog and behavior are unchanged.

## Delete — do not maintain

- `WorkTreeProjection.openChildren(of:excluding:)`, `rehomeDestination(of:excluding:)`.
- `WorkWindow.childQuestion(for:completed:)`, `ChildQuestion.shown` / `.parents` / `.moveButtonTitle` / `.endsGrandchildren` as stored fields, `rehomedInto`, the `shown.isSuperset` guard.
- `WorkDesktopNavigationTests` cases that pin nested-batch preflight arithmetic; their scenarios move to Rust tests on `completion_preview`.
- Survives: `hasOpenChildren` (sidebar disclosure), `children(of:)` (detail view), `store.canApply`, `TaskChildPolicy.question`, the Reopen Notice, ⌘Z for childless completions.

## Demo

Against a live local `lf` (`LOOPFLOW_TEST_LF`): open Desktop on a parent with one open child, file a second child from a terminal with Desktop's feed paused, click **Complete** → the sheet lists both. Then: sheet open, file a third child, click **Abandon Children** → sheet reopens with three, nothing was written. Merge both children's PRs → sheet offers **Finish Children**.

## Verify

```bash
env $(env | grep '^LF_' | cut -d= -f1 | sed 's/^/-u /') cargo test -p loopflow-storage --lib sqlite::children:: < /dev/null
env … cargo test -p loopflow-execution --lib ops::task:: < /dev/null
env … cargo test -p loopflow --lib server::schema:: < /dev/null        # fixtures + server_schema.json
scripts/test_desktop.sh --filter 'LiveWorkTransportTests/completeParent'
scripts/test_desktop.sh --filter 'WorkDesktopNavigationTests|ServerProtocolTests|WorkReviewTests'
uv run python scripts/loopflow-dev.py screenshots
```

Expected: preview cases (selected child excluded; selected ancestor skipped as destination; grandchild in `descendants`; `all_merged` false when a merged child has an unmerged child; ended ID skipped); refusal cases (null choice, unseen direct child under rehome, unseen grandchild under abandon only, leaf with a choice still queues); the live test files a child behind Desktop's back and sees the sheet, not a Notice.

Fixtures: `work_completion.json`, `work_completion_answer.json`, `error_open_children.json`, updated `work_complete.json` under `rust/loopflow-execution/tests/fixtures/dto/server/`, regenerated `tests/fixtures/dto/server_schema.json`, Swift round-trips in `ServerProtocolTests`.

## Slices (one PR, riskiest first)

1. Rust write: `ChildChoice`, `seen` check, typed refusal, leaf rule, revision 67, fixtures. CLI unchanged in behavior.
2. Rust read: `completion_preview`, contract types, `Read::WorkCompletion`, catalog row, schema.
3. Swift wire: models, `ServedRead`/`ServedWrite`, `ServerError.openChildren`, transports (live and fixture), iPhone call sites.
4. `WorkWindow` loop and sheet from the preview; delete the mirrors and their tests.
5. Finish Children variant; snapshot scene; `docs/surfaces.md` and `docs/server.md`; `release/unreleased/` note for the revision.

## Visual Intent

- **Chrome budget.** Zero new chrome. Same sheet, same 480 pt `SheetSurface.formWidth`, same three-button row; the Finish variant swaps the red button out rather than adding a fourth.
- **Hierarchy.** Unchanged: `Typography.lede` question dominates, child names are content, consequence lines recede as `MetaText`. In the Finish variant the single consequence line replaces both abandon lines.
- **Surfaces and themes.** `SheetSurface`, `LoopflowButtonStyle()` / `.destructive` / one `.accent`, `MetaText`. Finish Children is the one accent; Move Children to … drops to the plain style there. No green for "merged", no badge or PR number on child rows.
- **Visual verification.** Keep `complete-children` and `complete-children-batch`; add `complete-children-finish` (1 parent, 2 merged children, `("sheet", 480, 200)`) to `OffscreenSnapshotHarnessTests.Surface.all`. Scenes mount the sheet from a `CompletionPreview` served by the live walkthrough fixture. Inspect all three in Loopflow Dark, Loopflow Light, and Terracotta.

## Boundaries

- **Latency.** One extra read before a completion that has a batch; a local SQLite snapshot walk over the selection's subtrees. The button shows nothing new while it runs; `triaging` already blocks a second click.
- **Authority.** PR phase is the Machine's recorded phase, the same fact settlement uses. The preview does not call GitHub and does not claim freshness beyond that.
- **Security review.** Not needed: no auth, credential, or outbound path changes; one read of planning rows already served by `work.ls`, one write precondition that only refuses more.

## Follow-ups (not this Task)

- iPhone: reopen its dialog on `openChildren` instead of a Notice; count from the preview.
- Desktop **Abandon Work** on a parent now receives the typed code and could ask the same question.
