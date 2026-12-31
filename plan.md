# 24ab2c — Diffs belong to a Workspace

## Outcome & demo

A turn card (`ChatTurnDiffCard`) shows what one Session changed between two
turn snapshots (`refs/lf/turns/`) in its own checkout, and **Changes** shows
what one checkout changed from its base. Both are facts about a **Workspace**,
not a **Work**.

This change replaces `work.diff` and `work.changes` with `workspace.diff` and
`workspace.changes` (protocol 66, exact match) across Rust, Desktop, and
Mobile:

- Any Session with a live Workspace—bound or unbound, on a Work page, Workspace
  page, or Session page—can expand `ChatTurnDiffCard` inline and jump to
  **Open in Changes** on that Workspace's `before → after` interval.
- Unbound Desktop Workspace and Session pages offer **Brief · Changes · Files**
  in the Companion `ModeStrip` (notes stay disabled when the checkout has no
  owning Work).
- Desktop **Changes** picks a `WorkspaceAddress` directly like **Files**,
  eliminating `ChangesScope` and its `.ambiguous` dead-end when a Work has
  multiple live Workspaces on one Machine.
- Mobile turn cards read patches from the Session's own `WorkspaceId` (even in
  an unbound Workspace); Mobile Changes/Diff/file references address the Work's
  live `WorkspaceAddress` and preserve the unreachable-Machine vs unstarted
  distinction.
- `lf work diff <ID>` continues working locally and across Machines through
  one path: resolve the Work's `(machine, Workspace)` with `route_to` +
  `workspace.ls`, then issue `workspace.changes` / `workspace.diff`. There is
  no separate local-store branch.

### Headless acceptance check

```bash
cargo test -p loopflow-execution --lib ops::workspace::files::diff::
cargo test -p loopflow --test served_reads workspace_
cargo test -p loopflow --test integration task_diff_tests::
cargo test -p loopflow --test integration dto_fixtures::
cargo run -p loopflow --bin lf -- server describe --json > tests/fixtures/dto/server_schema.json
cargo test -p loopflow --lib server::schema::
swift test --disable-sandbox --package-path swift --filter 'DTOFixtureTests|ChatTurnDiffTests|WorkCompanionTests|ServerProtocolTests|MobileRemoteWorkTests'
uv run python scripts/check_repo_rules.py
```

The test that fails if the core bug returns: a served `workspace.diff` and
`workspace.changes` request against a live Workspace with `work_id IS NULL`
returns the patch and file list between two `refs/lf/turns/` snapshots (and
against its `base_commit` for `base: "parent"`), while `server_schema.json`
lists `workspace.diff` / `workspace.changes`, omits `work.diff` /
`work.changes`, and pins `x-revision: 66` / `x-min-revision: 66`.

### Interactive demo

1. `lf worktree create probe`, start a Session there (unbound, or bound to a
   Work that has a different checkout), and have it edit a file.
2. Desktop, that Session's page (or the bound Work's page): the turn card shows
   a disclosure chevron; expanding renders the patch; **Open in Changes** pins
   Companion **Changes** to that Workspace's `before → after`; **Workspace
   changes** returns to the full comparison for that Workspace.
3. Unbound Workspace page: Companion strip reads **Brief · Changes · Files**;
   line notes are absent.
4. iPhone Simulator: a bound Session's turn card expands and Changes opens a
   file diff.

## Noun inventory

| Noun | Disposition | Reason / target |
|---|---|---|
| `work.diff` / `work.changes` (`Read::WorkDiff`, `Read::WorkChanges`) | **deleted** | Replaced by `workspace.diff` / `workspace.changes` in protocol 66; two keys for one question caused unbound failures and multi-workspace ambiguity. |
| `TaskChangesSnapshot` / `TaskDiffSnapshot` / `TaskChangedFile` / `TaskCommit` | **collapsed** | Renamed to `WorkspaceChangesSnapshot`, `WorkspaceDiffSnapshot`, `WorkspaceChangedFile`, `WorkspaceCommit` (dropping `work_id` and `identifier`, mirroring `WorkspaceFileSnapshot` in protocol 63). |
| `TaskComparison`, `comparison_context`, `task_diff`, `task_changes` | **deleted** | Replaced by `workspace_changes(&WorkspaceRecord, ...)` and `workspace_diff(&WorkspaceRecord, ...)` built directly on existing `CheckoutComparison` in `ops/workspace/files/diff.rs`. |
| `ChangesScope` (+ `.ambiguous`, `.chooseMachine`) | **deleted** | Existed only because `work.changes` took `(work_id, machine)` instead of `WorkspaceAddress`. Sibling Task `03042e` (PR #2434) already landed; Desktop Changes collapses onto `checkouts(for:)` + `WorkCompanionStore.resolve(_:)` + Workspace `DropdownMenu` like `filesMode`. |
| `ViewAddress.Turn` | **survives** | Holds `(before, after)` commit OIDs for a pinned turn interval. Does **not** gain a `workspace` field; the checkout lives beside it on the target. |
| `ViewAddress.Target.changes(checkout:turn:)` | **survives** (reshaped) | `.changes(machineId: String?, turn:)` becomes `.changes(checkout: WorkspaceAddress? = nil, turn: Turn? = nil)`. One optional `WorkspaceAddress` replaces a Machine half and a Workspace half that could disagree: `nil` means "resolve for this page", a value names the checkout. Encodes as `machineId` + `workspace`; a persisted target with `machineId` alone (pre-66) decodes to `checkout: nil`. `ViewAddress` is Swift-only local state (no Rust mirror, no DTO fixture). |
| Session checkout (`files` in `WorkSessionDeckView.chatActions`) | **survives** (sole resolver) | `projection.checkouts(for: address.place)` filtered to `address.machine`, used when exactly one remains: the Session's own live Workspace, else its Work's. Already feeds `pages` and file completions; `readPatch` and `openChanges` join it rather than adding a stricter second resolver. |
| `workspace.diff` / `workspace.changes` (`Read::WorkspaceDiff`, `Read::WorkspaceChanges`) | **survives** (new wire ops) | The sole wire operations for checkout diffs and file-change inventories, keyed by `(workspace_id, machine)`, running `OnMachine`. |
| `WorkspaceAddress` | **survives** | Canonical `(workspace: WorkspaceId, machine: String)` identity shared by Desktop Files, Desktop Changes, Desktop Chat turn actions, and Mobile. |
| `CheckoutComparison` | **survives** | Existing Work-free Git diff engine in `ops/workspace/files/diff.rs` (#2481); now owns `changes_snapshot`, `diff_snapshot`, `draft_snapshot`, and `count_changes`. |
| `file_context` / `file_store` | **deleted** | Their only production callers are `comparison_context` (deleted) and `task_diff.rs` (pager cwd, `--difftool` cwd). Both read `Workspace.path` from the `workspace.ls` reply instead. `TaskCheckout` and `store.task_checkout` stay for `pr_landing`, `context`, and `work_route`. |
| `task_workspace_context` | **survives** | Prompt workspace summary, rewired directly onto `CheckoutComparison`. |
| `lf work diff <ID>` CLI command | **survives** | People and Skills name a Work, not a Workspace ID (`tour`, `docs/work.md`). One helper in `task_diff.rs` resolves `(Option<MachineId>, Workspace)` via `route_to` + `Read::WorkspaceList { work_id, machine }` and feeds `Read::WorkspaceChanges` / `Read::WorkspaceDiff`; the Rust twin of Mobile's `RemoteMobileClient.placement(for:)`. |
| `TaskSession.workspaceId` (Swift) | **survives** (reshaped) | Preserves `SessionRecord.workspace?.id` (currently discarded in `TaskSession.init(_:)`) so Mobile headless session sheets resolve their own Workspace for turn patches. |

**Migration-only pieces:** None in SQLite (no tables, columns, triggers, or
migrations change). Wire compatibility is an exact-match protocol bump
(`65 → 66`) documented in `release/unreleased/protocol-66-workspace-diffs.md`.

## Probe findings (de-risking)

1. **`parent` base equality (verified in code + real DB):**
   `store.task()` (`rust/loopflow-storage/src/sqlite/children.rs:1690-1705`)
   already reads `COALESCE(c.base_commit, '')` from `LEFT JOIN workspaces c`,
   not from `tasks.base_commit`. Probing `~/.lf/loopflow.db` confirmed 90 live
   bound Workspaces and 0 empty `workspaces.base_commit` rows.
   `WorkspaceRecord.base_commit` is already the exact source `work.diff` and
   `workspace_file` both use.
2. **Remote CLI seam (`lf work diff` across Machines):**
   `Read::WorkspaceList { work_id: Some(work_id), machine: Some(machine) }`
   runs `OnWork` (`catalog.rs:223`), routes via `work_route::route_to` as a
   repository-scoped `PeerRead`, and returns live Workspaces on that Machine.
   Then `Read::WorkspaceDiff` / `Read::WorkspaceChanges` run `OnMachine`,
   dispatching via `take_machine()` → `explicit_peer(&id)` → `query_in(None, ...)`
   as `ClientMessage::Request` over SSH—the exact transport `workspace.file.read`
   uses—and `Connection::send_as` automatically uses `request.upload` for
   oversize escaped `draft` payloads up to `MAX_BULK`.
3. **Sibling `03042e` status:**
   Already completed and merged (`ef45c9e01c`, PR #2434). No rebase conflict
   remains; deleting `ChangesScope` now avoids carrying a dead workaround.
4. **Sibling endpoints & session launches:**
   Matches protocol 63/65 (`workspace.file.read`, `workspace.files.*`, PR
   #2457): `workspace::live(workspace_id)?` resolves bound and unbound
   checkouts identically for both chat-only (unbound) and Work-bound sessions.
   `Read::workspace_id(&self)` wires `require_peer_workspace(repository, id)`
   automatically in `server/service.rs:1024`.

## Source of truth & affected surfaces

### Canonical records & wire contract

- **Checkout & base:** `workspaces` row (`WorkspaceRecord { id, path, base_commit, ended_at, .. }`) read through `ops::workspace::live(workspace_id)?`.
- **Turn snapshots:** Git refs `refs/lf/turns/<session_id>/<seq>` inside the Session's checkout repository (`git/turn_snapshots.rs`).
- **Wire operations (protocol 66, `REVISION = 66`, `MIN_REVISION = 66`):**
  ```rust
  #[serde(rename = "workspace.changes")]
  WorkspaceChanges {
      workspace_id: WorkspaceId,
      #[serde(deserialize_with = "Option::deserialize")]
      machine: Option<MachineId>,
      base: String,
      #[serde(deserialize_with = "Option::deserialize")]
      head: Option<String>,
  }

  #[serde(rename = "workspace.diff")]
  WorkspaceDiff {
      workspace_id: WorkspaceId,
      #[serde(deserialize_with = "Option::deserialize")]
      machine: Option<MachineId>,
      #[serde(deserialize_with = "Option::deserialize")]
      path: Option<String>,
      base: String,
      #[serde(deserialize_with = "Option::deserialize")]
      draft: Option<String>,
      #[serde(deserialize_with = "Option::deserialize")]
      head: Option<String>,
  }
  ```
  - Catalog: `read("workspace.diff").runs(OnMachine)`, `read("workspace.changes").runs(OnMachine)`.
  - `address_of!`: `(None, Some(machine))`; `Read::workspace_id`: returns `Some(workspace_id)`.
  - `Read::argv()`: returns `None` (like `workspace.file.*`).
  - `Read::input()`: `Self::WorkspaceDiff { draft, .. } => draft.as_deref()`.
  - `base` / `head` grammar unchanged: `"parent"` (`WorkspaceRecord.base_commit`), `"head"` (`HEAD`), or 40-hex commit SHA.
- **Wire replies (zero defaults; every nullable key required):**
  - `WorkspaceChangesSnapshot { base_commit, head_commit, commits: Vec<WorkspaceCommit>, files: Vec<WorkspaceChangedFile>, scratch, scratch_truncated }` — required-nullable: `files[].old_path`, `files[].lines`.
  - `WorkspaceDiffSnapshot { base_commit, head_commit, path, patch, binary, truncated }` — required-nullable: `head_commit`, `path`.
  - Drops `work_id` and `identifier`.

### Consumers & error/absence semantics

| Surface | Address resolution | Absent / error state meaning |
|---|---|---|
| **Server (`read.rs`)** | `workspace::live(workspace_id)?` on hosting Machine | Unknown or ended Workspace → `not_found` (`{"workspace_id": id}`). Expired turn OID → Git `rev-parse` error. `head` + `draft` together or `draft` without `path` → `invalid` / OpsError. |
| **CLI (`lf work diff`)** | Always: `route_to(&work_id, None)` → `workspace.ls { work_id, machine }` → first live Workspace → `workspace.changes` / `workspace.diff` (the served read runs in-process when the route is this Machine). Pager and `--difftool` take their cwd from that `Workspace.path` when the route is this Machine; `--difftool` on another Machine's Work refuses as it does today. | No live Workspace → `not_found` (`reason: "not_started"`, `task_id`). Remote Machine down → `unavailable` with Machine diagnosis. `--json` omits `work_id`/`identifier`. |
| **Desktop Chat (`WorkSessionDeckView.chatActions`)** | The existing `files` address (see Noun inventory): the Session's own live Workspace, else its Work's sole live Workspace on `address.machine`. `readPatch` and `openChanges` are `files.map { … }`, no longer `work.map { … }`. A `before → after` interval is two commit OIDs, so any checkout of the same repository on that Machine returns the same patch; the fallback can only fail (other repository → Git `rev-parse` error + **Retry patch**), never show a wrong diff. | No address (`files == nil`) → `readPatch = nil`, `openChanges = nil`; turn card stays a plain meta line with no disclosure chevron. Workspace ended between projection and read → `not_found`, card shows error + **Retry patch**. |
| **Desktop Companion (`WorkDetailView` / `WorkChangesView`)** | `CompanionMode.modes(for: nil)` returns `[.brief, .changes, .files]`. `changesMode` starts from `choices = checkouts(for: selection)`; if `.changes(checkout, _)` names a live `WorkspaceAddress` not already in `choices` (e.g. a bound Session's unbound Workspace opened from a `.work` page), prepends it to `choices`. `companion.resolve(choices)` has one order for Changes: the target's `checkout` when present in `choices`, else `companion.checkout`, else the sole choice (the `matching.count == 1` per-Machine branch is deleted with `ChangesScope`). The Workspace `DropdownMenu` sets `companion.checkout` and navigates to `.changes(checkout: files)` with no `turn` (an interval is a fact about the checkout it was taken in), so Files and Changes follow the same last-picked Workspace. Notes (`ReviewComments?`) come from `projection.pageOwner(files, asking: binding)`. | `choices.isEmpty` → `StateView("No Workspace yet")`. Multiple checkouts with none resolved → `StateView("Select an active Workspace")`. Machine away → `machineUnavailability` + Retry. Unbound page (`pageOwner == nil`) → read-only diff, no line-note editor. Button to leave turn view reads **"Workspace changes"** and navigates to `.changes(checkout: files)`. |
| **Mobile (`WorkPanelsView`, `WorkChangesView`, `WorkDiffView`, `SessionFileReferenceView`, `WorkPlacement`)** | Chat `readPatch`: the same rule as Desktop Chat. Resolve the open Session's `workspaceId` from `row?.placements` (`SessionStatus.workspaceId`) or `taskSessions` (`TaskSession.workspaceId`), else `row?.workspace`; `nil` disables disclosure. Changes/Diff/FileRef: use `row?.workspace` when present; if `nil`, resolve via `RemoteMobileClient.placement(for: work).address` (same pattern as `WorkFilesTree` and `client.file(work:)`). | Unreachable owner throws from `placement(for:)` → `"Changes unavailable"` / `"Couldn’t load"` with Retry (never falsely claims `"No Workspace yet"`). Confirmed zero live Workspaces → `"No Workspace yet"`. |
| **Docs & fixtures** | `tests/fixtures/dto/task_files.json`, `server_schema.json`, `rust/loopflow-execution/tests/fixtures/dto/server/{hello,readiness,status,welcome,workspace_changes,workspace_diff}.json`, `docs/server.md`, `docs/surfaces.md`, `docs/view-ontology.md`, `DESIGN.md`, `rust/loopflow/src/server/README.md`, `release/unreleased/protocol-66-workspace-diffs.md`. | Exact schema match enforced by `server::schema::*`, `dto_fixtures::*`, `ServerProtocolTests`, `DTOFixtureTests`, `scripts/check_repo_rules.py`. |

### Docs edited before implementation (`write-docs`)

- `docs/server.md`
- `docs/surfaces.md`
- `docs/view-ontology.md`
- `DESIGN.md`
- `rust/loopflow/src/server/README.md`
- `release/unreleased/protocol-66-workspace-diffs.md`

## Boundaries & security

- **Size & latency limits:** Patches and drafts remain capped at `MAX_FILE_BYTES` (1 MB) with `truncated: true` reported honestly; `PINNED_PATCH_FLAGS` isolate Git output from per-Machine diff config. Escaped JSON requests exceeding `MAX_MESSAGE` (1 MiB) continue using `request.upload` up to `MAX_BULK` (32 MiB).
- **Path & repository containment:** Every file `path` passes `validate_workspace_relative_path` (rejects empty, absolute, `..`). Draft diffs write only to a private `tempfile::tempdir()` without touching the worktree or index. On `PeerRead`, `Read::workspace_id()` enforces `require_peer_workspace(repository, workspace_id)` so a peer cannot read a Workspace outside its addressed repository.
- **Auth & remote carriers:** No changes to Tailscale/mobile auth, local Unix socket admission, Modal/Daytona credential forwarding, telemetry, or release/install publishing. `lf security-review` is not required.
- **Recovery:** Ended Workspaces return structured `not_found` (`workspace_id`); unreachable Machines keep existing `unavailable` / `machineUnavailability` handling with Retry; persisted Desktop `ViewAddress.Target.changes` entries without `workspace` decode to `checkout: nil` and resolve like a fresh visit.

## What goes

Delete in this same change (no compatibility shims or dual-write adapters):

- **Rust wire & catalog:** `Read::WorkDiff`, `Read::WorkChanges`, their `CATALOG` rows, `argv()` arms, and `rust/loopflow-execution/tests/fixtures/dto/server/{work_diff,work_changes}.json` (replaced by `workspace_diff.json` / `workspace_changes.json`).
- **Rust ops:** `TaskComparison`, `comparison_context`, `task_diff`, `task_changes`, `TaskDiffSnapshot`, `TaskChangesSnapshot`, `TaskChangedFile`, `TaskCommit` in `rust/loopflow-execution/src/ops/task.rs` and `snapshot.rs`.
- **Swift shared:** `swift/Loopflow/Models/TaskChanges.swift` (replaced by `WorkspaceChanges.swift`), `ServedRead.workChanges` / `.workDiff`, `RegistryQuery.workChanges` / `.workDiff`.
- **Swift Desktop:** `ChangesScope` (and its `.ambiguous` / `.chooseMachine` states) in `WorkCompanionStore.swift`, `WorkDetailView.changes(_ work:...)`, and the `ChangesScope`-only unit tests in `WorkCompanionTests.swift` (replaced with Workspace-selection tests).
- **Exclusions (not this Task):**
  - Reading turn snapshots once no checkout of the Session's repository is live on its Machine (would require a Session- or repository-keyed read). While the Session's Work still has a live Workspace there, the `files` fallback already covers it.
  - Structured `"expired snapshot"` error code when Git prunes `refs/lf/turns/` after 64 captures / 14 days (keeps existing `rev-parse` error).
  - Adding an unbound Workspace page to Mobile.

## Passes

Land as one coherent protocol-66 PR across 4 passes (riskiest first):

1. **Rust engine, CLI seam, wire protocol 66, and fixtures** (proves the remote CLI routing + unbound Workspace diff end-to-end):
   - Move `changes_snapshot`, `diff_snapshot`, `draft_snapshot`, `count_changes`, `untracked_changes`, and `Workspace{ChangesSnapshot,DiffSnapshot,ChangedFile,Commit}` into `rust/loopflow-execution/src/ops/workspace/files/diff.rs` with `workspace_changes(&WorkspaceRecord, ...)` and `workspace_diff(&WorkspaceRecord, ...)`. Rewire `task_workspace_context` directly onto `CheckoutComparison`; delete `TaskComparison`, `comparison_context`, `task_diff`, `task_changes`.
   - Replace `Read::WorkDiff` / `Read::WorkChanges` with `Read::WorkspaceDiff` / `Read::WorkspaceChanges` (`Runs::OnMachine`, `workspace_id()` wired), bump `wire::REVISION` / `MIN_REVISION` to `66`, update `server/catalog.rs`, `server/schema.rs`, `server/peers.rs`, fixtures (`workspace_diff.json`, `workspace_changes.json`, `hello/readiness/status/welcome.json`, `tests/fixtures/dto/task_files.json`), regenerate `server_schema.json`, and add `release/unreleased/protocol-66-workspace-diffs.md`.
   - Rewire `lf work diff` (`bin/lf.rs`, `lf/commands/task_diff.rs`) onto one resolver (`route_to` + `workspace.ls` → `(Option<MachineId>, Workspace)`) shared by the patch and `--files` paths, keeping `--difftool`, pager, `--draft`, and `not_started` intact. Pager and `--difftool` use `Workspace.path`; delete `file_context` and `file_store` (move the `task_diff_tests.rs` reader onto the store it already opens).
   - Update Rust tests (`ops::workspace::files::diff::*`, `ops::task::tests`, `task_initialization_tests`, `served_reads`, `machine_commands`, `dto_fixtures`, `task_diff_tests`) and add an unbound-Workspace turn-diff test in `served_reads.rs`.
2. **Swift shared contract & Desktop**:
   - Bump `ServerProtocol.revision` / `minRevision` to `66`; replace `TaskChanges.swift` with `WorkspaceChanges.swift`; replace `ServedRead` / `RegistryQuery` `.workChanges` / `.workDiff` with `.workspaceChanges` / `.workspaceDiff`; update `ChatTurnDiffCard`, `SessionChatView`, `SessionChatModel`, `DTOFixtureTests`, `ServerProtocolTests`, `ChatTurnDiffTests`, `SessionChatViewTests`.
   - Update `CompanionMode.modes(for: nil)` to `[.brief, .changes, .files]` and reshape `ViewAddress.Target.changes` to `(checkout: WorkspaceAddress?, turn: Turn?)` (encode `machineId` + `workspace`; decode a lone `machineId` as `checkout: nil`), with a decode test for the pre-66 persisted shape.
   - Delete `ChangesScope`; rewrite `WorkDetailView.changesMode` to resolve `WorkspaceAddress` from `checkouts(for: selection)` (plus explicit live turn workspace); pass `comments: ReviewComments?` from `pageOwner(files, asking: binding)` to `WorkChangesView`; rename `"Work changes"` → `"Workspace changes"`.
   - Update `WorkSessionDeckView.chatActions` so `readPatch` and `openChanges` map over the existing `files` address (`query.workspaceDiff(files, …)`, `.changes(checkout: files, turn:)`) instead of `work`.
   - Update Desktop tests (`WorkCompanionTests`, `OffscreenSnapshotHarnessTests`) including unbound Session turn-card expansion, Open in Changes on a bound Session in an unbound Workspace, and multi-Workspace Changes selection on one Machine.
3. **Mobile**:
   - Add `workspaceId: WorkspaceId?` to `TaskSession` (populated from `SessionRecord.workspace?.id`).
   - Add `changes(work:)` / `diff(work:...)` helpers in `WorkPlacement.swift` (mirroring `file(work:)` so unreachable owners throw while confirmed unstarted Works return `WorkNotStarted`).
   - Update `WorkPanelsView`, `WorkChangesView`, `WorkDiffView`, and `SessionFileReferenceView` to query `workspaceChanges` / `workspaceDiff` by `WorkspaceAddress` (and resolve turn card `readPatch` from the Session's own `workspaceId` first).
   - Update `WorkFeedTests`, `MachineThemeTests`, and `MobileRemoteWorkTests`.
4. **Docs, design checks, and visual verification**:
   - Update `docs/server.md`, `docs/surfaces.md`, `DESIGN.md`, and `rust/loopflow/src/server/README.md`.
   - Run headless Rust + Swift suites, `DesignDisciplineTests` / `DesignRatchetTests`, and `scripts/check_repo_rules.py`.
   - Render and inspect Desktop screenshots (`uv run python scripts/loopflow-dev.py screenshots`) across `Loopflow Dark`, `Loopflow Light`, and `Terracotta` plus an iPhone Simulator screenshot of an expanded turn card / Changes diff.

## Deferred findings

For `ship-review`; none blocks the outcome.

- **Work → Workspace is picked in three places.** `store.task()` joins the
  Work's home-repository Workspace (`c.repo_id = t.repository_id`),
  `task_checkout_in` takes any live row, and Mobile `placement(for:)` plus the
  new CLI resolver take the first from `workspace.ls`. They can only disagree
  for a Work with live Workspaces in two repositories on one Machine
  (`workspaces_live_work_repo` allows it); the live store has 0 such Works out
  of 90 bound Workspaces. Separate outcome if it ever appears: order
  `workspace.ls { work_id }` home repository first and let every caller keep
  taking the first. Note, not a fix.
- **`base: "parent"` is a Task-era word.** It now means "this Workspace's
  `base_commit`" on a read that knows no Work or parent. Renaming the token
  touches every Swift default and the CLI `--base parent`; separate outcome,
  small, and free only while protocol 66 is unshipped.
- **A turn interval needs a repository, not a Workspace.** `refs/lf/turns/` and
  the commits they name live in the repository's shared store, so the patch
  outlives the worktree that made it. `workspace.diff` is the right address
  while a checkout is live; a Session-keyed read would close the remaining gap
  listed under Exclusions. Separate outcome.
- **Two selection memories in Companion.** `companion.checkout` (Files) and the
  `.changes(checkout:)` target now both hold a `WorkspaceAddress`. The plan
  keeps them in step through the dropdown; whether `.files` should carry its
  checkout on the target too (and `companion.checkout` disappear) is a
  separate, Desktop-only outcome.

## Visual Intent

- **Chrome budget.** No new chrome, no added headers or toolbars. The single
  `PaneHeader` `ModeStrip` on unbound Desktop Workspace and Session pages gains
  one existing item (**Changes**, `⌥⌘2`, quiet icon when inactive, icon + label
  when active) so the strip reads `Brief · Changes · Files`; nothing folds or
  exceeds the 32 pt Compact / 38 pt Comfortable header budget. On multi-checkout
  Work pages, the Changes picker reuses the existing single `DropdownMenu`
  layout from **Files** and removes the `.ambiguous` dead-end state.
- **Hierarchy.** Unchanged: the active pane (`Session` or `Companion`) owns a
  single focused stage; `WindowHeader` and `sidebarFirstControl.minY ==
  topRowStage.minY` stay untouched. In Chat, `ChatTurnDiffCard` remains a quiet
  secondary `Typography.meta` line (`textSecondary`) that recedes when
  collapsed; the `codeWell` patch well dominates only when expanded. On unbound
  pages, the diff is read-only (no note editor chrome).
- **Surfaces and themes.** Strictly reuses `ModeStrip`, `MetaLine`,
  `DropdownMenu`, `DiffSurface`, `codeWell`, `LoopflowButtonStyle`,
  `RexIconButton`, `InlineCallout.diffTruncation`, `StateView`, and
  `ReadingView`. No new tokens, colors, borders, or leading stripes across all
  24 themes.
- **Visual verification.** Render and directly inspect Desktop screenshots via
  `uv run python scripts/loopflow-dev.py screenshots` (unbound Session/Workspace
  page with turn card collapsed, turn card expanded, and Companion **Changes**
  pinned to a turn interval) in **Loopflow Dark**, **Loopflow Light**, and
  **Terracotta**, plus an iPhone Simulator capture of an expanded turn card /
  diff sheet before publishing.
