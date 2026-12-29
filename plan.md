# 91c11c — One repository rule for Review page operations

Indivisible change, one PR. The wire change, the compiler, the grant and the
three bridges have to move together.

## Observations (HEAD f855b535)

A compiled page's `data-lf` operations get `directory` = the build checkout root
(`page/operations.rs` `compile_operation`). Only the four `memory.*` writes have a
`directory` field among the grantable kinds (`page_grant.rs` test
`a_page_is_granted_nothing_…`). `work.create` / `work.update` resolve their
checkout from the Work (`write.rs` `parent_scope`).

Three rules pick the checkout today:

| Where | Sent to | `directory` used |
|---|---|---|
| Desktop, local page | local server | the build worktree, as stamped |
| Desktop, remote page | **local** server | `query.repositoryPath(workspace.repository)`, local checkout (`WorkReviewView.swift:196` `localDirectoryOverride`) |
| Mobile, any page | paired Machine | the stamped path from the build Machine, unchanged (`MobileReviewPage.runOperation`) |

What breaks:
- **Mobile, cross-Machine:** a page from a Workspace on Machine B, opened while
  paired to Machine A, sends B's worktree path to A. `memory::write_repository`
  fails with "Memory changes require a repository checkout".
- **Desktop remote, `target: ambient`:** `memory.add` with an ambient target
  resolves its owner from the checkout (`ops/memory.rs` `select_owner` →
  `select_execution_work(cwd)`). The stamped worktree picks the page's Task. The
  override's main checkout picks whatever that checkout is bound to, usually the
  repository. Same button, different owner.

Checked every `memory.*` operation for checkout dependence:
- `memory.edit` and `memory.retire` look up by ID prefix inside the repository
  (`Scope::Repository` → `MemoryLookup::Prefix`), so the checkout doesn't matter.
- `memory.promote` with `task`/`wave`/`repository` resolves through
  `work_at(repo, address)`, which uses the canonical main root (`repository::discover`)
  and doesn't depend on the checkout either. With `ambient` it means "one step up",
  which has no owner lookup.
- `memory.add` with `ambient` is the **only** case that reads the checkout.

The repository rule already exists in two places:
- `Write::run_here` rewrites `directory` to `work_route::repository_path(&sender.repository)` for writes forwarded by peers.
- Desktop `WorkMemoryView` calls `query.repositoryPath(repository)` before every memory write.

## What to build

**Rule:** a memory write names its repository. The Machine that serves it runs it
in that Machine's own registered checkout of that repository
(`work_route::repository_path`). Clients never name a checkout path.

1. **Wire:** for `MemoryAdd`, `MemoryEdit`, `MemoryPromote` and `MemoryRetire` in
   `rust/loopflow/src/lf/commands/write.rs`, replace `directory: PathBuf` with
   `repository: RepositoryId`. Each arm calls
   `memory::write_repository(&work_route::repository_path(&repository)?, …)`.
   Take the four out of `directory_of!`. In `run_here`, require
   `repository == sender.repository`, or overwrite it the way `directory` is
   overwritten today (see questions). Bump `machine/wire.rs` `REVISION` 55 → 56.
2. **Served `memory.add` ambient:** with no checkout of its own, ambient has
   nothing to select. In `write_repository`, give `Scope::Repository` + `Ambient`
   the repository as owner. Don't call `select_owner` with a stand-in cwd.
3. **Compiler** (`page/operations.rs`):
   - fill a required `repository` from `Checkout::repository`, the repository's Work turned into a `RepositoryId`; bail with the existing "requires" error when unplanned
   - drop the `directory` fill
   - rewrite a `memory.add` `target: ambient` to the page's own Work (stamp `WorkStamp::Task{issue}` → `{"kind":"task","id":…}`, `Wave` → `wave`, otherwise `repository`), so the stamp freezes the owner the author saw at build
4. **Grant** (`page_grant.rs` `declared`): `memory.*` is allowed when
   `value["repository"]` equals the stamp's repository (`repository_work(&directory)`).
   Today it checks `value["directory"] == directory`. `PageActions.directory` stays: it's
   how a stamp names its repository at grant time.
5. **Bridges, delete the rules:**
   - `TaskHTMLView.swift`: delete `TaskHTMLBridge.localDirectoryOverride`, the
     handler's copy, and the `fields["directory"]` rewrite. Send the operation as
     stamped. Local and remote pages both go to the local server; that is the
     current target for remote pages, now right for ambient too.
   - `WorkReviewView.swift`: delete the `local` constant and the override closure.
   - Mobile `MobileReviewPage`: no change. Stamped operations are now valid on
     whichever Machine is paired.
6. **Swift mirrors:**
   - `RegistryQuery.swift`: `memoryAdd/Edit/Promote/Retire(directory:)` becomes `(repository:)`.
   - `PendingChanges.swift`: update the matchers.
   - `WorkMemoryView`: keep `directory` for `watchMemory` reads only; writes pass `repository.rawValue`.
7. **Fixtures:**
   - `rust/loopflow-execution/tests/fixtures/dto/server/memory_{add,edit}.json` (and promote/retire if present): `"directory":"/repo"` becomes `"repository":"repo_…"`.
   - Regenerate `tests/fixtures/dto/server_schema.json`.
   - Update `ServerProtocolTests.swift`.
8. **Release note** `release/unreleased/page-operations-repository.md`:
   - revision 56 needs an exact match
   - pages built before this carry `directory` and their memory buttons now answer `invalid`, so rebuild them with `lf page build`

## Delete — do not maintain

- `TaskHTMLBridge.localDirectoryOverride`, the handler's field, the
  `fields["directory"]` rewrite and the `local` check in `WorkReviewView.reader`, the only constructor at HEAD.
- The `"directory"` fill branch in `compile_operation`.
- `directory` on the four memory writes, and their entries in `directory_of!`.
- The `directory` comparison in `declared`.
- `runtime.js`: the unused `const directory` (line 16) and `"directory"` in the
  `summarizeOperation` skip list. Add `"repository"` to that list so receipts stay quiet.
- Must survive: `PageActions.directory` (grant-time repository identity),
  `watchMemory(directory:)` reads (see follow-ups), and the CLI `Scope::Cli`
  path, which still selects by cwd.

## Demo

On Mobile, paired to the Mac, open a Task's Review page from a Workspace on
another Machine. Press a `memory.add` button and confirm. The receipt reads
`Ran memory.add`, and the note appears under that Task in Desktop's Memory pane.
Before this change, the same press answers "Memory changes require a repository
checkout". On Desktop, an `ambient` button on a remote Task's page files to that
Task. Before, it filed to the repository.

## Verify (headless)

Unset `LF_*` and use `< /dev/null`, as in AGENTS.md.

- `cargo test -p loopflow --lib page::operations::` — the new test: an ambient
  `memory.add` compiles to the stamp's Task, with `repository` set and no `directory`.
- `cargo test -p loopflow --lib server::page_grant::` — the grantable set is
  unchanged, and a `memory.*` naming a different repository is refused.
- `cargo test -p loopflow --test page_tests repository_page_memory` — an end-to-end page memory write passes.
- `cargo test -p loopflow --lib served_memory_requires_a_registered_repository` —
  rewritten to name a `repository`. An unregistered repository gives `NotFound` from `repository_path`.
- A new `run_here` test: a forwarded `memory.add` runs in the receiver's checkout.
- `swift test --filter ServerProtocolTests` — memory writes round-trip with `repository`.

## Slices (riskiest first)

1. Wire, `write_repository` ambient, fixtures, revision bump, Rust tests. This is
   the only place that changes semantics.
2. Compiler and grant (`operations.rs`, `page_grant.rs`) plus the page_tests e2e.
3. Swift: RegistryQuery, PendingChanges, WorkMemoryView, then delete the bridge
   override (Desktop). Build `LoopflowMac` and `LoopflowiOS`.
4. Release note, `runtime.js` cleanup, `lf page build` on one scratch page to check the stamp by eye.

## Follow-ups (not here)

- `memory.list` / `watchMemory` reads still take `directory`. The same rule would
  let `WorkMemoryView` drop its `repositoryPath` round trip altogether.
