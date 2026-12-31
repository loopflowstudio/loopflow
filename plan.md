# Turn patches read from the Session, not a Workspace

Task 84454f. Follow-up to 24ab2c (PR #2485). Indivisible change, one PR (protocol 68 couples Rust, Desktop, and Mobile). Wave: flow.

## Outcome & demo

Every turn diff card in Chat (Desktop and Mobile) expands to its patch for as long as the Session's `refs/lf/turns/<session>/*` captures are retained (64 captures / 14 days), whether the Session's worktree still stands, was removed after landing, or shares a Work with multiple live Workspaces. Forking a turn from an expanded card also works after worktree cleanup.

**Headless acceptance check:**
```bash
env $(env | grep '^LF_' | cut -d= -f1 | sed 's/^/-u /') \
  cargo test -p loopflow --test served_reads turn_patch < /dev/null
```
Creates a linked worktree, records Start and End turn captures around tracked, untracked, and tracked-`.lf` edits, runs `git worktree remove --force`, then calls `session.turn_patch` over the server socket and asserts:
1. The returned `WorkspaceDiffSnapshot` contains the tracked and untracked edits and excludes `.lf` (matching `session.turn_diffs` counts).
2. A foreign commit OID, an unknown pair, or a Session whose repository is missing from disk returns the same `not_found` with `data.{session_id,before_oid,after_oid}`.
3. `workspace.diff` and `workspace.changes` still answer the same OID pair while the checkout stands (Desktop's "Open in Changes" keeps sending turn OIDs there).

**Interactive verification:**
- Desktop & Mobile: open a Session from a landed Task whose worktree was pruned within the last 14 days; expand a turn card; the patch renders (previously a bare summary line with no disclosure chevron). Clicking Fork creates a child Work and checkout at that turn's captured tree.

## Observations (this Machine, 2026-12-31)

- `refs/lf/turns/<session>/<seq>` sit in the repository's common Git directory; `git worktree remove` deletes none of them.
- `turn_snapshots::checkout_captures` already resolves the repository as `worktree_root(record.cwd)` else `worktree_root(record.repo)`, and `relocate_repository` already updates `agent_sessions.repo`, so `session.turn_diffs` keeps answering after cleanup and relocation.
- On this Machine, 351 of the 400 newest Sessions have a missing `cwd` and an existing `repo`; 3,160 of 3,256 Sessions with retained turn refs (97%) have no checkout left, and `git -C <main repo> diff <before> <after>` succeeds on them.
- `stats` excludes `.lf` via `NON_SOURCE_PATHSPECS`, while `workspace.diff` does not — today a turn committing a tracked `.lf` file shows more files in the expanded patch than its own card header counts.
- `ops::turn_fork` passes `record.cwd` to `snapshot_head`, `task_create`, `task_checkout`, and `main_repo_root` (all of which fail once the worktree is removed), and calls `session_turn_diffs` (which runs `numstat` on every turn, loads up to 8 transcript pages, and caps results at 32 KiB `READ_BYTES`). Verified `task_create` and `task_checkout` (`prepare_task`) immediately resolve `main_repo_root(repo)` and work from the primary checkout.
- On Mobile, `MobileWorkRow.turnCheckout(for:listed:)`, `MobileWorkRow.Placement.turnCheckout(for:listed:)`, `WorkPanelsView.turnCheckout(for:)`, `SessionChatContainerView.checkout`, and `TaskSession.checkout` exist solely to feed `workspace.diff` for turn cards.

## Noun inventory

No SQLite migration and no migration-only nouns.

| Noun | Disposition | Reason / target |
| --- | --- | --- |
| `session.turn_patch` (`Read::SessionTurnPatch`, `ServedRead.sessionTurnPatch`) | **survives** (new) | One-shot Session-addressed read returning the patch between one retained capture pair of that Session from the repository object store, independent of live Workspaces. |
| `WorkspaceDiffSnapshot` / `SessionChatModel.TurnPatch` | **collapsed** | Reused directly as `session.turn_patch`'s wire result (`base_commit` = `before_oid`, `head_commit` = `Some(after_oid)`, `path: null`) via a new `WorkspaceDiffSnapshot::from_patch_bytes` constructor over `CheckoutDiff::from_bytes`. No new patch DTO. |
| `turn_snapshots::RetainedTurn` + `retained_turn(store, record, after_oid)` | **survives** (new) | The one answer to "is this OID a turn this Session still keeps, and where": `{ repo, before: Option<String>, after: String, recorded_at }` from `checkout_captures` + `pairs`, or `None`. `turn_patch` and `turn_fork` both go through it, so a turn is resolved one way. No transcript join, no 32 KiB card cap. |
| `turn_snapshots::TurnPatch` (enum `Patch` / `Unretained` / `NoRepository`) | **deleted** (never added) | `turn_patch` returns `Result<Option<Vec<u8>>>`. A missing repository leaves no retained pair with trees, so it is already `None`; `session.turn_diffs` shows no expandable card in that state, so a separate wire answer has no caller. Also avoids a second `TurnPatch` beside Swift's `SessionChatModel.TurnPatch`. |
| `turn_snapshots::capture_repo` | **deleted** (never added) | `checkout_captures` already returns the repository it resolved; `RetainedTurn.repo` carries it to `turn_fork`. No second resolver to keep in step. |
| `turn_snapshots::retained_end_capture` | **collapsed** | Into `retained_turn`. |
| `git::PINNED_PATCH_FLAGS` | **collapsed** | Lifted from `ops/workspace/files/diff.rs` to `git/mod.rs` (`pub(crate)`) so `workspace.diff` and `turn_patch` pin identical diff flags. |
| `workspace.diff` (for turn cards) | **deleted** (from turn cards); **survives** for Changes, drafts, and `lf work diff` | Turn cards stop reading from live Workspaces. `workspace.diff` stays for working-tree/draft/Changes diffs. |
| `MobileWorkRow.turnCheckout(for:listed:)`, `Placement.turnCheckout(for:listed:)`, `WorkPanelsView.turnCheckout(for:)` | **deleted** | Only existed to resolve a `WorkspaceAddress` for turn-card `workspace.diff` on Mobile. |
| `SessionChatContainerView.checkout` | **deleted** | Only consumed by Mobile's turn-card `readPatch`. |
| `TaskSession.checkout` | **deleted** | Only consumed by `WorkPanelsView.turnCheckout(for:)`. `SessionRecord.workspace` stays untouched on the `session.ls` wire DTO. |
| `WorkSessionDeckView` `files` (sole-live-Workspace lookup) | **survives** (narrowed) | Still serves `pages`, `openChanges` ("Open in Changes"), and file completions on Desktop; `readPatch` drops its dependency on `files`. |

## Source of truth & affected surfaces

**Canonical record & store:**
- Session record in SQLite (`agent_sessions.cwd`, `agent_sessions.repo`) + Git refs `refs/lf/turns/<session>/<seq>` in the repository's common Git directory.
- `checkout_captures` keeps its existing resolution (`worktree_root(&record.cwd)`, else `record.repo` via `worktree_root`) and stays the only place that picks the repository.
- `retained_turn(store, record, after_oid) -> Result<Option<RetainedTurn>>`: load `checkout_captures(store, record)?`, find the pair in `pairs(&snapshots)` whose `last.tree().as_deref() == Some(after_oid)`, and return `RetainedTurn { repo, before: first.tree(), after: last.oid, recorded_at }`. `None` when no repository resolves or no pair matches.
- `turn_patch(store, record, before_oid, after_oid) -> Result<Option<Vec<u8>>>`:
  1. `retained_turn(store, record, after_oid)?`; return `None` unless `turn.before.as_deref() == Some(before_oid)`.
  2. Run `git diff --find-renames --no-textconv <PINNED_PATCH_FLAGS> <turn.before> <turn.after> -- . <NON_SOURCE_PATHSPECS>` via `run_git` (`observe::git`), passing the OIDs from `RetainedTurn` — never the raw request strings.
  3. Return `Some(bytes)`.
- `stats`, `latest_edit`, and `turn_patch` share one private pathspec helper (`-- .` + `NON_SOURCE_PATHSPECS`) so card counts and rendered patches always cover the exact same files.

**Wire API (`rust/loopflow/src/lf/commands/read.rs`, `server/catalog.rs`, `server/schema.rs`):**
```rust
/// The patch between one turn's two checkout captures.
#[serde(rename = "session.turn_patch")]
#[schemars(extend("x-result" = generator.subschema_for::<files::WorkspaceDiffSnapshot>()))]
SessionTurnPatch {
    session_id: LfSessionId,
    #[serde(deserialize_with = "Option::deserialize")]
    work_id: Option<WorkId>,
    #[serde(deserialize_with = "Option::deserialize")]
    machine: Option<MachineId>,
    before_oid: String,
    after_oid: String,
}
```
- Catalog: `answer("session.turn_patch").runs(OnMachineOrWork)` beside `session.turn_diffs` (one-shot `x-subscribable: false`, since a pair of commit OIDs is immutable). Same `address_of!` arm as `SessionTurnDiffs`; `argv()` and `directory_mut()` return `None`.
- Protocol: bump `REVISION` and `MIN_REVISION` 67 → 68 in `rust/loopflow-execution/src/machine/wire.rs` and `swift/Loopflow/Services/ServerProtocol.swift`, update `hello`/`welcome`/`status`/`readiness` fixtures and `rust/loopflow/src/server/README.md`, add `release/unreleased/protocol-68-turn-patch.md`, pin `rust/loopflow-execution/tests/fixtures/dto/server/session_turn_patch.json` (and optional response example or reuse `WorkspaceDiffSnapshot`), register in `server/schema.rs`, and regenerate `tests/fixtures/dto/server_schema.json`.

**Consumers:**
- **Rust `ops/turn_fork.rs`:** uses `turn_snapshots::retained_turn(&store.sqlite, &record, after_oid)`, then passes `&turn.repo` to `snapshot_head`, `task_create`, `task_checkout`, and `main_repo_root`. `None` keeps today's `"<oid> is not a turn capture of Session <id>"` refusal.
- **Swift shared (`RegistryQuery.swift`):** adds `ServedRead.sessionTurnPatch(session:task:machine:before:after:)` and `RegistryQuery.sessionTurnPatch(...) -> WorkspaceDiffSnapshot`.
- **Desktop (`WorkSessionDeckView.swift`):** `readPatch` always calls `query.sessionTurnPatch(session: key.sessionId, task: key.task, machine: key.machineId, before: before, after: after)`; no `files` guard. `openChanges` keeps `files.map { ... }` so "Open in Changes" stays present only when a live checkout resolves.
- **Mobile (`SessionTranscriptStream.swift`, `SessionChatContainerView.swift`, `WorkPanelsView.swift`, `MobileReadyView.swift`):** adds `SessionTranscriptStream.loadTurnPatch(before:after:)` (routing on `(session: sessionID, task: work, machine: route.machine)`); `SessionChatContainerView` calls it unconditionally and drops `checkout`.
- **Docs (`docs/server.md`):** add `session.turn_patch` to the `session.*` table as the read for a turn card. Keep the `workspace.diff` sentence about `before_oid` / `after_oid`, reworded to say it compares a turn file by file in a live checkout (what Desktop's Changes does) and that `.lf` paths appear there but not in `session.turn_patch`.

**Absent and error states (never collapsed into an empty patch):**

| State | Wire answer |
| --- | --- |
| Session unknown (or no store) | `not_found`, `"Session <id> was not found"`, `data: {"id": "<session_id>"}` |
| Pair is not a retained Start/End interval of this Session on this Machine (expired, pruned, foreign OID, or the repository folder is gone) | `not_found`, `"This turn's checkout snapshots are not kept on this Machine"`, `data: {"session_id", "before_oid", "after_oid"}` |
| Patch exceeds 1 MB (`MAX_FILE_BYTES`) | `WorkspaceDiffSnapshot` with first 1 MB and `truncated: true` |
| Binary changes | `WorkspaceDiffSnapshot` with `binary: true` |

`ChatTurnDiffCard` already renders failures inline with a "Retry patch" button and shows `InlineCallout.diffTruncation` when `truncated == true`.

## Boundaries & security

- **Latency & size:** `turn_patch` runs one `git for-each-ref --count=64` (bounded to 64 refs for one Session) plus one `git diff` between two local trees through `observe::git` (`GIT_OPTIONAL_LOCKS=0`, no process `cwd` change, no SQLite write). Output is capped at `MAX_FILE_BYTES` (1 MB) in `CheckoutDiff::from_bytes`, matching `workspace.diff`.
- **Untrusted input & authorization:** `before_oid` and `after_oid` arrive over local, SSH peer, and Tailscale remote carriers. `turn_patch` never passes request strings to `git`: it matches them against `pairs(&snapshots)` for the requested `session_id` and invokes `git diff` only on the verified `first.oid` / `last.oid` commit SHAs from `refs/lf/turns/<session>/*` with `--no-ext-diff --no-textconv`. This prevents Git option injection, external textconv execution, and arbitrary commit disclosure outside the Session's retained captures. `turn_fork` gets the same validation from the same `retained_turn` call.
- **Security review:** No auth, credential, or outbound-data changes; standard diff review suffices (`lf security-review` not required unless peer routing changes).
- **Retention & rentals:** Retention stays 64 captures / 14 days. A Session from a returned rental loses its refs at give-back; `session.turn_diffs` already omits those cards.

## Visual Intent

- **Chrome budget.** Zero chrome added or removed. `WindowHeader`, `PaneHeader`, and the 2-row composer are untouched. `ChatTurnDiffCard` keeps its single disclosure row; the only UI change is that cards whose worktree was removed now render the existing disclosure chevron instead of a bare non-expandable summary line.
- **Hierarchy.** Unchanged: transcript content dominates; turn cards remain `Typography.meta` secondary ink, collapsed by default, expanding into `codeWell`. "Open in Changes" remains omitted when no live checkout exists.
- **Surfaces and themes.** Reuses `ChatTurnDiffCard`, `codeWell`, `LoopflowButtonStyle`, and `InlineCallout.diffTruncation` with no new colors, tokens, or primitives.
- **Visual verification.** Run `uv run python scripts/loopflow-dev.py screenshots` (Desktop) and Mobile Simulator `testChatShowsCheckoutSnapshots` (iOS) across `Loopflow Dark`, `Loopflow Light`, and `Terracotta`, inspecting the expanded turn-card PNGs directly for a Session with no live checkout before publishing.

## What goes

**Deleted in the same change:**
- `WorkSessionDeckView.swift`: `readPatch: files.map { ... workspaceDiff ... }`.
- `SessionChatContainerView.swift`: `let checkout: WorkspaceAddress?` and `readPatch: checkout.map { ... workspaceDiff ... }`.
- `MobileWorkList.swift`: `MobileWorkRow.turnCheckout(for:listed:)` and `MobileWorkRow.Placement.turnCheckout(for:listed:)`.
- `WorkPanelsView.swift`: `turnCheckout(for:)` and `checkout:` argument at `SessionChatContainerView(...)`.
- `MobileReadyView.swift`: `checkout:` argument at `SessionChatContainerView(...)`.
- `TaskWork.swift`: `TaskSession.checkout` property and `checkout:` parameter.
- `ops/turn_fork.rs`: `record.cwd` reads and `session_turn_diffs` call (replaced by `retained_turn`).
- Obsolete tests:
  - `WorkScopesTests.swift`: `turnPatchesStayOnTheSessionMachineEvenWhenWorkLivesElsewhere` (tested deleted `turnCheckout`).
  - `DTOFixtureTests.swift`: `TaskSession(record).checkout` assertion (keep `record.workspace?.address` check on `SessionRecord`).
  - `WorkCompanionTests.swift`: assertions that `readPatch == nil` when 0 or 2 live checkouts exist (`openChanges == nil` stays asserted).

**Kept on purpose:**
- `served_reads.rs` `workspace_turn_diff_and_changes_open_for_a_bound_session_in_an_unbound_checkout`: its turn-OID `Read::WorkspaceDiff` and `Read::WorkspaceChanges` calls stay. `WorkChangesView.load` still sends `turn.before` / `turn.after` to both, so this is the test that fails when "Open in Changes" for a turn breaks. The `session.turn_patch` test is added beside it.

**Out of scope / kept:**
- `workspace.diff` itself stays for Changes, drafts, and `lf work diff`.
- Desktop's sole-live-Workspace lookup (`files`) stays for `pages`, `openChanges`, and file completions.
- Snapshot retention window (64 / 14 days) and rental give-back ref preservation.

## Passes

1. **Store read + shared pathspecs (`loopflow-execution`) — proves the core mechanism.**
   Lift `PINNED_PATCH_FLAGS` to `git/mod.rs`, share the `NON_SOURCE_PATHSPECS` tail between `stats`, `latest_edit`, and `turn_patch`, add `RetainedTurn` + `retained_turn` + `turn_patch` in `git/turn_snapshots.rs`, and expose `WorkspaceDiffSnapshot::from_patch_bytes` in `ops/workspace/files/diff.rs`. Add unit tests covering linked-worktree removal, `.lf` exclusion agreement between `stats` and `turn_patch`, foreign-OID and missing-repository refusal (both `None`), a `before_oid` that belongs to a different turn (`None`), and 1 MB truncation.
2. **Wire operation & protocol 68 (`loopflow`, fixtures, docs).**
   Add `Read::SessionTurnPatch`, `answer("session.turn_patch").runs(OnMachineOrWork)` in `catalog.rs`, handler mapping `None` to the structured `not_found`, `session_turn_patch.json` fixture + `server/schema.rs` registration + regenerated `tests/fixtures/dto/server_schema.json`, protocol bump 67 → 68 (`machine/wire.rs`, `hello`/`welcome`/`status`/`readiness` fixtures, `server/README.md`), `release/unreleased/protocol-68-turn-patch.md`, `docs/server.md`, and the `served_reads` removed-worktree integration test.
3. **Fork after cleanup (`ops/turn_fork.rs`).**
   Switch `turn_fork` to `retained_turn`, keeping the existing not-a-turn-capture refusal for `None`, and add a removed-worktree test in `ops/turn_fork.rs` verifying child Work + checkout creation and restored uncommitted edits.
4. **Swift clients, deletions, tests & visual verification (`swift/`).**
   Bump `ServerProtocol` 67 → 68, add `ServedRead.sessionTurnPatch` and `RegistryQuery.sessionTurnPatch`, wire `WorkSessionDeckView` (Desktop) and `SessionTranscriptStream` / `SessionChatContainerView` (Mobile), delete Mobile's `turnCheckout` / `SessionChatContainerView.checkout` / `TaskSession.checkout`, update `ServerProtocolTests`, `ChatTurnDiffTests`, `WorkCompanionTests`, `WorkScopesTests`, `DTOFixtureTests`, `WorkFeedTests`, and `SessionChatTests` (including no-checkout expansion), and capture + inspect Desktop and Mobile screenshots across `Loopflow Dark`, `Loopflow Light`, and `Terracotta`.

## Deferred findings

For `ship-review`; none blocks the outcome.

- **A turn has two addresses on the wire.** `session.turn_fork` names it by `after_oid`; `session.turn_patch` by `(before_oid, after_oid)`. Kept: the pair is what the card holds, what `workspace.diff` takes, and it makes the answer a pure function of the request, which is the reason the read is one-shot. Server-side both resolve through `retained_turn(after_oid)`; `before_oid` is only checked. Alternative: drop `before_oid` from `session.turn_patch`. Cheap to change at the next protocol bump.
- **A turn card and "Open in Changes" can disagree about `.lf`.** The card's counts and patch exclude `.lf`; Changes reads `workspace.changes` / `workspace.diff` for the same OIDs and lists a committed `.lf` file. Before this change the card's patch and Changes agreed and the card's header was the odd one out. Making Changes exclude `.lf` for a turn is a separate outcome (small: one pathspec in `CheckoutComparison` when `head` is set, plus Desktop screenshots).
- **`WorkspaceDiffSnapshot` now answers a Session read with no Workspace.** Reused because `ChatTurnDiffCard` already parses it and `path` is already nullable. A rename to something like `PatchSnapshot` touches Rust, Swift, and four fixtures for no behavior; not filed.
- **Note (speculative):** two End captures in the same second with identical tree, HEAD, and `turn_id` share one commit OID. `retained_turn` returns the first pair; the `before_oid` check then refuses the other. No observed case.

## Docs written

- `docs/server.md` — protocol 68, `session.turn_patch` in the `session.*` table, new `Reading turn patches` section with request/response example and absence semantics, and `Reading Workspace diffs` clarified for `.lf/` inclusion vs `session.turn_patch`.
- `docs/surfaces.md` — Chat turn cards expand from retained repository snapshots on Desktop and Mobile after worktree cleanup or with multiple live Workspaces; **Open in Changes** still requires a live checkout; **Fork** works after worktree removal.
- `docs/view-ontology.md` — added `session.turn_patch` to the Files & Changes contract row and guardrail.
- `rust/loopflow/src/server/README.md` — revision 68 and `session.turn_patch` catalog note.
- `release/unreleased/protocol-68-turn-patch.md` — protocol 68 upgrade note.

## Open

See `.lf/scratch/questions.md`.
