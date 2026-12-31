# Whole file for a pinned turn, without a checkout

Task `a7521b`. Follow-up to `9fdcad` (PR #2506), ship-review f1 choice 1a.
Indivisible change: one protocol revision (`70 → 71`), one PR, `desktop` flow.

## Outcome & demo

A pinned Chat turn in Desktop Companion **Changes** always offers **Whole
file**, even with zero checkouts or multiple live Workspaces. Reading a turn
file goes through `session.turn_file` against the Session's retained Git
capture commits (`refs/lf/turns/<session_id>/*`), matching `session.turn_changes`
and `session.turn_patch`. Workspace changes and Files are untouched.

**Demo (interactive):** Open a Chat turn in **Changes**, remove its Workspace
(`lf ws rm`), and reopen the pinned turn: the diff still renders, **Whole
file** is enabled, pressing it shows the after-side source at the cursor line,
and on a removed line it shows the before side. Add a second live Workspace for
the Work: **Whole file** stays open instead of snapping back to the diff.

**Headless acceptance check:**
- `cargo test -p loopflow --test served_reads turn_patch_and_fork_survive_removing_the_last_workspace`
  (extended to read before/after/missing/renamed/binary/truncated/invalid/unretained
  files through `session.turn_file` after `git worktree remove --force`)
- `cargo test -p loopflow schema`
- Swift tests: `ServerProtocolTests`, `WorkCompanionTests`
  (`pinnedTurnSurvivesZeroOneAndMultipleCheckouts`,
  `wholeFileFollowsTheSelectedSideAndReviewNotesReanchor`)
- `uv run python scripts/loopflow-dev.py screenshots --themes "Loopflow Dark,Loopflow Light,Terracotta"`
  and direct inspection of `work-turn-changes*` and `work-turn-whole-file*` PNGs.

## Noun inventory

| Noun | Disposition | Reason / distinct behavior |
| --- | --- | --- |
| `session.turn_file` (`Read::SessionTurnFile`) | **survives (new)** | One-shot `on_machine_or_work` read of one file from a retained `(before_oid, after_oid)` turn capture without a live Workspace. |
| `TurnSide` (`before` \| `after`) | **survives (new, Rust wire only)** | Restricts `session.turn_file` to the retained pair's two endpoints so requests cannot probe arbitrary commits outside the turn. Rust has no diff-side enum to reuse. |
| Swift `TurnSide` | **deleted (never built)** | `ReviewSelection.Side` in shared `Loopflow` already is this enum with the wire's raw values (`old = "before"`, `new = "after"`) and already tags every diff row; `sessionTurnFile(side:)` takes it and sends `side.rawValue`. |
| `WorkspaceFileSnapshot` / `WorkspaceFileState` | **collapsed (reused)** | Existing file-snapshot wire DTO returned unchanged by `session.turn_file` (`read_only_reason: "A committed version is read-only."`). |
| `turn_snapshots::RetainedPair` | **survives (extended)** | Already resolves the Session repo (`cwd`, else `record.repo`) and proves pair retention; gains only `repo(&self) -> &Path`. The command already holds both OIDs and picks one by `side` after `retained_pair` proves them, so `git::turn_snapshots` never learns `TurnSide`. |
| `files::read_committed` | **collapsed (exported)** | Exports existing private `committed_file_snapshot` (`ls-tree -l -z`, `git_blob_prefix`, binary sniff, 1 MB text cap) so `workspace.file.read(at:)` and `session.turn_file` share one reader. |
| `SourceOrigin` (`LoopflowMac`) | **deleted (never built)** | It would restate `ChangesSource` plus a side. `WorkSourceView` instead drops `files`/`query`/`revision` for one `read: () async throws -> WorkspaceFileSnapshot` closure; each caller already knows its address and already sets `.id(…)`. No enum, no dispatch helper. |
| `WorkChangesView.toolbar(_:canReadFile:)` `canReadFile` | **deleted** | Whole file is unconditionally shown once the selected patch loads for both `.workspace` and `.turn`. |
| `WorkChangesView.preview(checkout:)` `checkout` param & fallback | **deleted** | Turns read via `query.sessionTurnFile` and never fall back to the diff when checkouts are 0 or >1. |
| `WorkChangesView.location.checkout` | **survives (narrowed)** | Kept only for review-note ownership (`comments`) and the **Workspace changes** button. |
| `workspace.file.read` (with `at`) | **survives** | Still serves Desktop **Files**, Workspace-changes **Whole file**, and Mobile file/diff sheets. |

Migration-only pieces: none (no SQLite migration; protocol `70 → 71` exact match
updates clients and servers together).

## Source of truth & affected surfaces

- **Canonical source:** The Session repository's Git object database (`record.cwd`
  if still present, else `record.repo`) and retained refs
  `refs/lf/turns/<session_id>/*`, gated by `turn_snapshots::retained_pair`.
- **Wire (`protocol 71`, exact match):**
  ```json
  {"kind":"session.turn_file","session_id":"…","work_id":"…|null","machine":"…|null",
   "before_oid":"…","after_oid":"…","side":"before|after","path":"src/retry.rs",
   "max_bytes":1048576}
  ```
  - Catalog row: `answer("session.turn_file").runs(OnMachineOrWork)` (one-shot,
    non-subscribable, `Replay::Body`, `PeerPipe::Pooled`).
  - `work_id`, `machine`, and `max_bytes` are required-nullable
    (`#[serde(deserialize_with = "Option::deserialize")]`).
  - `side` picks `before_oid` or `after_oid`; `path` is read literally at that
    commit (`CompanionPatch.source(at:)` already picks `old_path` on removed
    lines / deleted files).
  - Any path present in the captured tree (tracked + non-ignored untracked) is
    readable; no extra filter to the turn's changed-file list.
  - Result: `WorkspaceFileSnapshot` (reused unchanged).
- **Affected surfaces (traced across siblings):**
  - **Rust server & model:** `loopflow-model::contract::TurnSide` (in
    `session_turn_diffs.rs`), `turn_snapshots::RetainedPair::repo`,
    `ops::workspace::files::read_committed`, `Read::SessionTurnFile` in
    `commands/read.rs` (same match arm as `SessionTurnChanges`/`SessionTurnPatch`,
    `argv()` returns `None`, `directory_mut()` returns `None`, `target` macro
    routes via `(work_id, machine)`), `server/catalog.rs`, `server/schema.rs`,
    `machine/wire.rs` (`REVISION`/`MIN_REVISION` = 71), handshake fixtures,
    `session_turn_file.json`, `tests/fixtures/dto/server_schema.json`,
    `release/unreleased/protocol-71-turn-file.md`.
  - **Desktop (`Loopflow` + `LoopflowMac`):** `ServedRead.sessionTurnFile` and
    `RegistryQuery.sessionTurnFile(...)` in `RegistryQuery.swift`,
    `ServerProtocol.revision`/`minRevision` = 71, `WorkSourceView(read:)` in `WorkFilesView.swift`, `WorkChangesView.swift`
    (`CompanionPatch.source(at:)` returns `side: ReviewSelection.Side` alongside
    `path`/`line`/`revision`; `preview` switches on `source` to build the
    `read` closure). Works identically for unbound Chat sessions (`task: nil`)
    and bound Work sessions (`task: workId`) via `window.deck.transcriptKey`.
  - **Mobile (`LoopflowiOS` / `LoopflowMobile`):** Traced and confirmed no UI
    change needed. Mobile only renders turn diffs inline in Chat cards
    (`SessionTranscriptStream.loadTurnPatch(..., path: nil)`) and does not pin
    turns into Changes; `MobileSheetContainerView`'s **Whole file** button only
    opens from Workspace `.diff(path, line)` in `WorkPanelsView`. Mobile picks
    up protocol 71 from shared `Loopflow`.
  - **Docs (drafted in place):**
    - `docs/server.md` (revision 71, `session.*` table row, and `session.turn_file` in `### Reading turn changes, patches, and files`)
    - `docs/surfaces.md` (remove checkout requirement for pinned turn **Whole file**)
    - `docs/view-ontology.md` (Files & Changes row)
    - `rust/loopflow/src/server/README.md` (revision 71 + `session.turn_file`)
    - `release/unreleased/protocol-71-turn-file.md` (protocol 71 upgrade note)
- **Absent & error states:**
  - Unknown Session → `NotFound` with `{"id": session_id}`.
  - Missing repo or `(before_oid, after_oid)` not retained (expired >14d,
    pruned >64 captures, swapped OIDs, or wrong Machine) → `NotFound` with
    `{"session_id", "before_oid", "after_oid"}`.
  - Path absent on requested side (e.g., `before` of a newly added file) →
    `Ok(WorkspaceFileSnapshot { state: Missing, read_only_reason: Some("A committed version is read-only."), .. })`.
  - Non-blob (directory) or invalid path (`../`, `/abs`, `""`) → error via
    `validate_workspace_relative_path` / `ls-tree` blob check (matching
    `workspace.file.read`).
  - Binary / oversize (>1 MB) / `max_bytes` exceeded / non-UTF-8 →
    `WorkspaceFileState::{Binary, Truncated, UnsupportedEncoding}`; Desktop
    renders `StateView(snapshot.state.title)`.

## Boundaries & security

- **Size & latency:** Reuses `read_committed`: `ls-tree -l -z` checks blob size
  before reading; `max_bytes` short-circuits to `Truncated` without invoking
  `cat-file`; blobs > `MAX_FILE_BYTES` (1,000,000 B) sniff only
  `BINARY_SNIFF_BYTES` (8,192 B) via `git_blob_prefix` (kills child `git`
  early); binary `data` caps at `MAX_BINARY_DATA_BYTES` (16 MiB); Desktop
  requests `maxBytes: 1_048_576`. Responses > `MAX_MESSAGE` (1 MiB) spill over
  the server's bulk transfer up to `MAX_BULK` (32 MiB).
- **Path & commit safety:** `retained_pair` proves `(before_oid, after_oid)` is
  a retained capture pair for `session_id`; `TurnSide` prevents passing an
  unrelated commit SHA. `validate_workspace_relative_path` rejects absolute
  paths and `..`. Probed `git ls-tree -l -z HEAD -- '[id].txt'`: matches tree
  entries literally without pathspec glob expansion (does not match `i.txt`).
- **Recovery:** Stateless read of immutable Git objects; safe to retry on
  pooled peer connections.
- **Security review:** `lf security-review` is not required — no auth, secrets,
  credential forwarding, telemetry, Tailscale auth, or release-publishing
  changes.

## What goes

- `canReadFile` parameter on `WorkChangesView.toolbar(_:)` and the `checkout`
  parameter on `WorkChangesView.preview`; the `if companion.diff.whole, let files = checkout`
  fallback to the diff.
- Obsolete assertions in `WorkCompanionTests.pinnedTurnSurvivesZeroOneAndMultipleCheckouts`
  (`Whole file == nil` with zero checkouts and `"The diff replaces Whole file
  when no checkout is unique"`) and `OffscreenSnapshotHarnessTests` (`Whole file
  == nil` in `.turnChanges`).
- Obsolete checkout-requirement sentences in `docs/surfaces.md` (lines 554–556).
- **Exclusions:** `workspace.file.read` (including `at`) stays untouched for
  Files and Workspace changes; Mobile UI is untouched.

## Visual Intent

- **Chrome budget.** No new chrome, headers, or controls. The existing quiet
  **Whole file / Back to diff** toolbar button is always present for pinned
  turns once the patch loads (matching Workspace changes), and the toolbar no
  longer shifts when checkouts appear or disappear.
- **Hierarchy.** Unchanged: the diff or source reading surface dominates; the
  `before → after` meta line and quiet toolbar controls recede.
- **Surfaces and themes.** Reuses `CodeSurface`, `ReadingView`, `StateView`,
  and `LoopflowButtonStyle(.quiet)`. No new colors, borders, or tokens.
- **Visual verification.** Capture `work-turn-changes` (diff with enabled
  **Whole file** button, no checkout) and new `work-turn-whole-file` (Whole
  file open with **Back to diff** and source rendered, no checkout) across
  `Loopflow Dark`, `Loopflow Light`, and `Terracotta`, and inspect every PNG
  directly before publishing.

## Passes

1. **Rust `session.turn_file` end-to-end + served read tests.**
   - Add `TurnSide` to `loopflow-model::contract`, `RetainedPair::repo`
     in `turn_snapshots.rs`, export `files::read_committed` in
     `ops/workspace/files/{mod→files.rs, read.rs}`, wire `Read::SessionTurnFile`
     in `commands/read.rs` and `server/catalog.rs`, and update the exhaustive
     `Read` match in `tests/served_reads.rs`.
   - Extend `turn_patch_and_fork_survive_removing_the_last_workspace` (after
     `git worktree remove --force`) to assert: after side of `source.txt` is
     `after\n` with `read_only_reason` and `revision`; before side is
     `before\n`; before side of `new.txt` is `Missing`; rename turn reads
     `new.txt` on `Before` and `[id].txt` on `After` (not `i.txt`);
     `binary.dat` is `Binary`; `max_bytes: 0` returns `Truncated` with
     `size_bytes`; unknown Session → `NotFound {id}`; swapped/unretained OIDs →
     `NotFound {session_id, before_oid, after_oid}`; invalid path (`../x`)
     errors.
   - Run `cargo test -p loopflow --test served_reads turn_patch_and_fork_survive_removing_the_last_workspace`.

2. **Protocol 71, schema, fixtures, release note, and docs.**
   - Bump `REVISION`/`MIN_REVISION` `70 → 71` in `machine/wire.rs` and
     `ServerProtocol.swift`; update `hello.json`, `welcome.json`, `status.json`,
     `readiness.json`.
   - Add `rust/loopflow-execution/tests/fixtures/dto/server/session_turn_file.json`,
     register it in `server/schema.rs` (including required-field omission test),
     and regenerate `tests/fixtures/dto/server_schema.json`.
   - Add `release/unreleased/protocol-71-turn-file.md` and update
     `docs/server.md`, `docs/surfaces.md`, `docs/view-ontology.md`, and
     `rust/loopflow/src/server/README.md`.
   - Run `cargo test -p loopflow schema`.

3. **Swift wire, `WorkSourceView(read:)` / `WorkChangesView`, tests, and Desktop screenshots.**
   - Add `ServedRead.sessionTurnFile` (taking `ReviewSelection.Side`) and
     `RegistryQuery.sessionTurnFile(...)` (`RegistryQuery.swift`), and wire
     parity test in `ServerProtocolTests.swift`.
   - Give `WorkSourceView` a `read` closure in place of `files`/`query`/`revision`;
     `WorkFilesView` passes `query.workspaceFile(files, path:, at: revision, …)`,
     `WorkChangesView.preview` passes `query.workspaceFile(address, …, at: source.revision)`
     for `.workspace` and `query.sessionTurnFile(…, side: source.side, …)` for
     `.turn` (`CompanionPatch.source(at:)` returns `side: ReviewSelection.Side`;
     remove `canReadFile` and `preview(checkout:)`; keep
     `.id(source.path).id(source.revision)`).
   - Update `CompanionFixture.query()` to serve `.sessionTurnFile`, invert
     `WorkCompanionTests.pinnedTurnSurvivesZeroOneAndMultipleCheckouts` (Whole
     file present with 0 checkouts, stays open as **Back to diff** with 2
     checkouts, logs `.sessionTurnFile`), and assert `.side` in
     `wholeFileFollowsTheSelectedSideAndReviewNotesReanchor`.
   - Update `OffscreenSnapshotHarnessTests.swift` (`.fileSource` passes a
     `read` closure, `.turnChanges` expects `Whole file` enabled, add
     `.turnWholeFile` → `work-turn-whole-file` showing open Whole file without a
     checkout).
   - Run Swift unit tests (`ServerProtocolTests`, `WorkCompanionTests`) and
     `uv run python scripts/loopflow-dev.py screenshots --themes "Loopflow Dark,Loopflow Light,Terracotta"`,
     then inspect every `work-turn-changes*` and `work-turn-whole-file*` PNG.

## Deferred findings

- **Note, not a fix:** a turn file's `read_only_reason` says "A committed
  version is read-only." A capture is a snapshot of the checkout, not something
  anyone committed. No Desktop or Mobile view on the turn path renders the
  sentence (`ReviewPageBridge` only tests it for `nil`), so the shared reader
  stays one function. Revisit if a surface ever shows it.
- **Constraint kept, cost recorded:** turns read through the Session even when a
  checkout is live (questions.md 3). A turn whose captures are not kept on this
  Machine loses Whole file together with its diff.
