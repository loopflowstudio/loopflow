# 24ab2c — Diffs belong to a Workspace

## Direction (quoted)

Task brief: "Add WorkspaceId-keyed diff/changes endpoints (workspace.diff /
workspace.changes) so bound Sessions running inside an unbound Workspace can
expand ChatTurnDiffCard and open Changes without requiring a WorkId on the
Workspace. Update Rust, Desktop, and Mobile wire contracts and fixtures."

Origin: 77b9b2 (PR #2429) ship-review f2, choice 2a. Sibling ad49bd already did
the same move for files (protocols 63 and 65).

## Observations

- A turn card's `before_oid`/`after_oid` are synthetic commits kept under
  `refs/lf/turns/` in the repository of the **Session's cwd**
  (`git/turn_snapshots.rs`). They are a fact about one checkout.
- `work.diff`/`work.changes` take a `WorkId`, look up
  `SELECT path FROM workspaces WHERE work_id=?1 AND ended_at IS NULL`
  (`task_checkout_in`) and compare there. So:
  - Work with no live Workspace: `not_found` / `not_started`.
  - Session bound to Work W but running in an unbound or other Workspace: the
    patch is read from W's checkout. It works only by accident (shared object
    store) or fails.
  - Work with two live Workspaces on one Machine: the first row wins silently.
    Desktop papers over this with `ChangesScope.Destination.ambiguous`
    ("Changes cannot distinguish multiple Workspaces on this Machine").
- Desktop builds `readPatch` and `openChanges` only when the page has a Work
  (`WorkSessionDeckView.chatActions`: `work.map { … }`), and
  `CompanionMode.modes(for: nil)` is `[.brief, .files]`. On an unbound Workspace
  or Session page the card is a line of text with no disclosure.
- The diff engine is already Work-free: `CheckoutComparison { worktree,
  base_commit, head_commit }` in `ops/workspace/files/diff.rs` (#2481).
  `TaskComparison` only adds `issue_identifier` and `task_id` to stamp onto the
  reply. No Swift code reads `identifier` or `workId` from either snapshot.
- Protocol is 65, exact match. Wire renames ship by bumping it
  (`tests/fixtures/dto/README.md`).

## Product model

A turn card shows what one Session changed in its checkout. Changes shows what
one checkout changed since its base. Both are questions about a Workspace. Work
was in the address only because diffs predate Workspace IDs.

So: **a diff is addressed by Workspace and Machine, never by Work.** Anything
that has a live Workspace can show its changes: a bound Work page, an unbound
Workspace page, and any Session page whose Session has a live Workspace.

## What to build — an indivisible change, one PR, protocol 66

Replace `work.diff` and `work.changes` with `workspace.diff` and
`workspace.changes`. Not add beside: two keys for one question is the bug
above, and the reply types would need a nullable `work_id` or a twin.

### Wire

```rust
// lf/commands/read.rs — replaces WorkChanges / WorkDiff
#[serde(rename = "workspace.changes")]
WorkspaceChanges { workspace_id: WorkspaceId, machine: Option<MachineId>,
                   base: String, head: Option<String> },
#[serde(rename = "workspace.diff")]
WorkspaceDiff    { workspace_id: WorkspaceId, machine: Option<MachineId>,
                   path: Option<String>, base: String,
                   head: Option<String>, draft: Option<String> },
```

- Catalog: `read("workspace.diff").runs(OnMachine)`, same for `.changes`,
  routed like `workspace.file.read` (`(None, Some(machine))`).
- `base`/`head` keep today's grammar: `parent`, `head`, or a 40-hex commit.
  `parent` is `WorkspaceRecord.base_commit`.
- Replies drop `identifier` and `work_id` and gain nothing, as
  `WorkspaceFileSnapshot` did in protocol 63:

```rust
pub struct WorkspaceChangesSnapshot { base_commit, head_commit, commits: Vec<WorkspaceCommit>,
                                      files: Vec<WorkspaceChangedFile>, scratch, scratch_truncated }
pub struct WorkspaceDiffSnapshot    { base_commit, head_commit: Option<_>, path: Option<_>,
                                      patch, binary, truncated }
```

`WorkspaceChangedFile`, `WorkspaceCommit`, `ChangedLines` keep their fields.
Required-nullable keys stay required (`old_path`, `lines`, `head_commit`, `path`).

### Rust

```rust
// ops/workspace/files/diff.rs — beside CheckoutComparison, shaped like workspace_file()
pub fn workspace_changes(record: &WorkspaceRecord, base: &str, head: Option<&str>)
    -> OpsResult<WorkspaceChangesSnapshot>;
pub fn workspace_diff(record: &WorkspaceRecord, path: Option<&str>, base: &str,
                      head: Option<&str>, draft: Option<&str>)
    -> OpsResult<WorkspaceDiffSnapshot>;
```

`changes_snapshot`, `diff_snapshot`, `draft_snapshot`, `count_changes` and
helpers move from `ops/task/snapshot.rs` onto `CheckoutComparison`. Served
reads resolve with `workspace::live(workspace_id)?`, as the file reads do.

`lf work diff <ID> [path] [--files]` stays a command. It resolves the Work's
live Workspace, then issues the Workspace-keyed read: locally from the store,
otherwise `work_route::route_to(work, None)` for the Machine and `workspace.ls
{ work_id, machine }` for the ID. No live Workspace keeps the `not_started`
refusal. `--json` output loses `work_id` and `identifier`.

### Desktop

- `RegistryQuery.workspaceChanges(_ address: WorkspaceAddress, base:, head:)`
  and `workspaceDiff(_ address:, path:, base:, head:, draft:)` replace
  `workChanges`/`workDiff`.
- `WorkSessionDeckView.chatActions`: `readPatch` and `openChanges` come from the
  Session's own live Workspace (`presentation.status.value.workspaceId` on
  `address.machine`), not from `work`. Ended or absent Workspace: both `nil`,
  the card stays a plain line, as today.
- `ViewAddress.Turn` gains `workspace: WorkspaceId`. A turn comparison names the
  checkout its snapshots live in, so "Open in Changes" from a Work page lands on
  the Session's Workspace even when the Work's own Workspace is a different one.
  A saved turn target without it decodes as no turn.
- `CompanionMode.modes`: Changes is offered when the page has a checkout, not
  when it has a Work. `WorkDetailView.changes` takes `checkouts(for: selection)`.
- `WorkChangesView(files:, comments: ReviewComments?, turn:)`: reads by `files`;
  `work` goes away. Notes need a review queue, so they are off when
  `pageOwner(files, asking:)` is nil. The return button reads "Workspace
  changes" (it says "Work changes" today).

### Mobile

- Turn cards: `readPatch` uses the Session's `workspaceId` and Machine.
- Changes panel, `WorkDiffView`, `SessionFileReferenceView`: keyed by the Work
  row's placement (`row?.workspace` → `WorkspaceAddress`). No placement is the
  empty state the `notStarted` catch produces today, decided on the phone.
- No new screens. Mobile has no unbound Workspace page.

## Failure and recovery

- Workspace ended between listing and read: `not_found` with `workspace_id`
  (from `workspace::live`). Card shows the text and "Retry patch"; Changes shows
  "Changes unavailable".
- Snapshot expired (64 kept, 14 days): `rev-parse` fails with Git's message.
  Unchanged from today; see questions.
- Machine away: existing `machineUnavailability` path, untouched.

## Demo

1. `lf worktree create probe`, start a Session there with no Task, ask it to
   edit one file.
2. Desktop, that Session's page: the turn card has a chevron; expanding shows
   the patch. "Open in Changes" opens the Companion on `before → after`.
   "Workspace changes" returns to the whole comparison.
3. The Companion strip on the unbound Workspace page now reads Brief, Changes,
   Files.
4. iPhone, a bound Session: the card expands as before.

## Verify (headless)

```bash
cargo test -p loopflow-execution --lib ops::workspace::files::diff::
cargo test -p loopflow --test served_reads workspace_       # unbound Workspace answers workspace.diff/.changes
cargo run -p loopflow --bin lf -- server describe --json > tests/fixtures/dto/server_schema.json
cargo test -p loopflow --lib server::schema::
cargo test -p loopflow --test integration dto_fixtures::
swift test --disable-sandbox --package-path swift --filter 'DTOFixtureTests|ChatTurnDiffTests|WorkCompanionTests|ServerProtocolTests'
uv run python scripts/check_repo_rules.py
```

Expected: schema lists `workspace.diff` and `workspace.changes` and neither
`work.diff` nor `work.changes`; `x-revision` and `x-min-revision` are 66. The
test that breaks when the feature breaks: a served `workspace.diff` on a
Workspace whose `work_id` is NULL returns the patch between two turn snapshots.

## Delete — do not maintain

- `Read::WorkDiff`, `Read::WorkChanges`, their catalog rows, `argv` arms, and
  `server/work_diff.json` / `work_changes.json` request fixtures (renamed).
- `TaskComparison`, `comparison_context`, `task_diff`, `task_changes` in
  `ops/task`. `task_workspace_context` survives, built on `CheckoutComparison`.
- `TaskDiffSnapshot`, `TaskChangesSnapshot`, `TaskChangedFile`, `TaskCommit` in
  Rust and `swift/Loopflow/Models/TaskChanges.swift` (renamed, two fields gone).
- Swift `workDiff`/`workChanges` and their `RegistryQuery` cases.
- Must survive: `file_context` and `TaskCheckout` for the local pager and
  `--difftool`; patch counting behavior (`count_changes` tests move with it).

## Slices, riskiest first

1. CLI seam: `lf work diff` resolving a Workspace for a Work another Machine
   runs. If `workspace.ls` cannot carry it cleanly, stop and see questions.
2. Rust wire: variants, catalog, moved functions, DTO renames, protocol 66,
   fixtures, schema, `docs/server.md`, `server/README.md`,
   `release/unreleased/protocol-66-workspace-diffs.md`.
3. Swift shared: DTOs, `RegistryQuery`, `ServerProtocol` 66, fixture tests.
4. Desktop: chat actions, `Turn.workspace`, Changes for any checkout.
5. Mobile: Workspace-keyed readers.
6. Screenshots, three themes.

## Follow-ups (not this Task)

- Changes picks a Workspace the way Files does, and `ChangesScope` with its
  `.ambiguous` state goes away. Touches the same lines as 03042e (b); sequence
  after it.
- A patch for a Session whose Workspace has ended. The snapshots outlive the
  Workspace record; only a Session-keyed read could reach them.

## Visual Intent

- **Chrome budget.** No new chrome. The Companion `PaneHeader` mode strip gains
  one existing item (Changes) on unbound pages; nothing folds.
- **Hierarchy.** Unchanged. The turn card stays a secondary meta line that
  recedes collapsed; the patch well dominates only once expanded.
- **Surfaces and themes.** Reuses `ModeStrip`, `MetaLine`, `DiffSurface`,
  `codeWell`, `LoopflowButtonStyle`, `StateView`, `ReadingView`. No new color.
- **Visual verification.** `uv run python scripts/loopflow-dev.py screenshots`
  for the unbound Session page (card collapsed, expanded, Changes on a turn) in
  Loopflow Dark, Loopflow Light and Terracotta; Simulator capture of the iPhone
  card expanded.
