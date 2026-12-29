# 8b004d — memory.* on the wire by ID

Indivisible change: one protocol revision (56 → 57, min 57), one PR. Follow-up
from 91c11c (#2394) ship-review f1, choice 1a.

## Problem (observed)

- `memory.ls` is the last memory operation that names a folder:
  `Read::MemoryList { directory: PathBuf, args: ListArgs }`
  (`rust/loopflow/src/lf/commands/read.rs:535`). Desktop must first ask
  `repo.path` for the checkout (`WorkMemorySheet`,
  `swift/LoopflowMac/Views/WorkMemoryView.swift:35`) before it can watch notes,
  and `read_list` runs `repository::discover(directory)`, so a registered
  repository whose folder is gone cannot list memory even though #2394 made it
  writable.
- Wire `MemoryTarget` (`memory::Target`, tagged `ambient|repository|wave|task`
  with free-text addresses) carries CLI selector semantics onto the wire:
  ambient means "follow the checkout" in the CLI, "repository" in a served add,
  "one step up" in a promote. The served path re-resolves addresses with
  `work_at(repo, address)`.

## What to build

Wire shapes (Rust `Read`/`Write` arms, Swift mirrors, schema fixture):

```text
memory.ls      { repository: RepositoryId, work_id: WorkId, local: bool, retired: bool }
memory.add     { repository: RepositoryId, work_id: WorkId, body: String }
memory.promote { repository: RepositoryId, id: String, target: WorkId | null }   // null = one step up
memory.edit / memory.retire   unchanged
```

- `memory.ls` takes a required `work_id`. No served client lists "across the
  repository" (Desktop always passed `.repository` or `.task`, which resolve to
  `Some(selected)`); that mode stays CLI-only (ambient at the repository
  checkout). `ListArgs` is flattened into the arm and deleted as a wire type.
- `memory.promote.target` is required-nullable
  (`#[serde(deserialize_with = "Option::deserialize")]`; Swift encodes explicit
  `null`).
- `memory::Target` leaves the wire: drop its `JsonSchema` derive and serde
  `deny_unknown_fields` tag shape only if nothing else deserializes it. It stays
  the CLI selector (`TargetArgs::target`) and the Review page shorthand parser.

### Key functions

```rust
// memory.rs — one projection, addressed by registration, no disk discovery.
pub(crate) fn read_by_id(repository: &RepositoryId, work: &WorkId, local: bool, retired: bool) -> Result<MemoryReading>;
pub(crate) fn subscribe_by_id(repository: RepositoryId, work: WorkId, local: bool, retired: bool, transport: Transport) -> Result<Option<Subscription>>;
```

- Both resolve `repository` through `work_route::registration` (path string as
  the storage key, like `write_repository`), refuse a removed/unknown
  registration with `checkout_refusal` (`not_found`, `checkout_missing`), and
  refuse a `work_id` outside that repository with `invalid` (use
  `ancestry::select_exact` the way `MemoryRepository::check_owner` does, or a
  new `SqliteStore::list_repository_memory(MemoryRepository, &WorkId, ...)`
  that checks inside the read savepoint — preferred, keeps the check in storage).
- The CLI `lf memory ls` keeps its `TargetArgs`; after resolving `Target` it
  calls the same inner `list` projection. `-s` on a registered checkout builds
  the by-ID subscription when the target resolves to a Work; the
  across-repository/unregistered fallbacks stay CLI-local.
- `Change` carries resolved IDs only: `Add { owner: &WorkId, .. }`,
  `Promote { id, target: Option<&WorkId> }`. `write_cli` resolves `Target`
  after opening the store (it already has directory, repo and repository id);
  `Scope::Repository` never resolves addresses. `Target::resolve` becomes
  CLI-only.
- Served writes must keep refusing an owner/destination outside the
  repository: `add_repository_memory` already runs `check_owner`; verify
  `promote_memory` checks the destination in `Scope::Repository` (storage
  `check_owner` at `work_memories.rs:404` — confirm it covers the explicit
  destination, not only the stored owner).
- `Read::directory_mut` drops `MemoryList`; peer reads check the read's
  `repository` against the route's repository (mirror
  `Write::memory_repository` → `invalid` on mismatch, `service.rs` ~960).
- `Read::argv` for `MemoryList`: `--work <work_id> memory ls --json [--local]
  [--retired]`. If the CLI cannot resolve a Work ID outside its checkout, keep
  the served-reads equivalence test running from the repository cwd.

### Review page shorthand (`page/operations.rs`)

Page authors keep writing `target: {"kind":"ambient"|"repository"|"task"|"wave", "id"?}`
for `memory.add` / `memory.promote`. Before required-field fill, the build
parses `target` as `memory::Target` and rewrites:

| page `target` | memory.add → `work_id` | memory.promote → `target` |
|---|---|---|
| omitted / ambient | page's Work (existing rule: steer Work, else repository; unregistered → build error) | `null` |
| repository | checkout's repository ID | repository ID |
| task / wave address | `work::lookup(checkout.root, address)` | same |

A looked-up Work outside the checkout's repository fails the build (same
message family as today's "names no Work here"). The serve-time "not
registered" refusals in `page_tests.rs:170-182` become build failures for
unknown addresses; a foreign-repository ID still fails at serve time with the
storage authority error. Stamped operations carry only wire fields.

### Swift

- Delete `MemoryTarget`, `MemoryListArgs`, `WorkMemorySheet`, and
  `WorkMemoryView.directory`. `WorkMemoryButton` presents
  `WorkMemoryView(repository:, work: work.id, name:, query:)` directly.
- `RegistryQuery.memoryLs(repository: WorkId, workId: WorkId, local:, retired:)`,
  `watchMemory(repository:workId:)`; `ServedWrite.memoryAdd(repository:, workId:, body:)`,
  `memoryPromote(repository:, id:, target: WorkId?)` (explicit null).
  `PendingChanges.swift:276` pattern follows.
- `WorkMemoryReading.selected` stays optional: CLI `--json` shares the type and
  can be null.

## Demo

Desktop Dev build: open a Task's Work page → Memory button → the sheet shows
notes immediately (no "find the checkout" step). Then remove the repository's
checkout folder (keep the registration) and reopen: notes still list, add/edit
still save. Before this change the second open fails with `repo.path` refused.

## Verify (headless)

- `cargo test -p loopflow --lib server::service::` — update
  `a_memory_watch_follows_served_edits_promotions_and_retirement` to
  `Read::MemoryList { repository, work_id, .. }`; extend
  `served_memory_follows_the_registered_plan_even_without_a_checkout` with a
  `memory.ls` after the folder is dropped (expect the saved note) and a foreign
  `work_id` (expect `invalid`).
- `cargo test -p loopflow --lib server::schema::` — `NOT_YET_BY_ID` drops
  `("memory.ls","directory")` (16 → 15); regenerate
  `tests/fixtures/dto/server_schema.json`.
- `cargo test -p loopflow --test page_tests` — shorthand expansion and the
  moved refusals.
- `cargo test -p loopflow --test served_reads` — equivalence with new argv.
- Fixtures `rust/loopflow-execution/tests/fixtures/dto/server/memory_{list,add,promote}.json`
  rewritten; Swift `workMemoryReadsAndWritesUseTheSharedFixtures` encodes
  byte-equal.
- Desktop flow screenshot of the Memory sheet (no visual change expected).

## Delete — do not maintain

- `WorkMemorySheet` and its `repo.path` pre-read; `WorkMemoryView.directory`.
- `ListArgs` as a wire type; `Read::MemoryList` in `directory_mut` and in
  `NOT_YET_BY_ID`.
- Swift `MemoryTarget`, `MemoryListArgs`.
- Served-path `Target` resolution in `save` (`Scope::Repository` branch of
  `resolve`); `Target`'s `JsonSchema` derive if unused.
- The post-deserialize ambient rewrite block in `page/operations.rs:186-200`
  (replaced by the pre-fill expansion).
- Must survive: CLI `lf memory ls|add|promote` selectors and output, page
  authoring syntax, `memory.edit`/`memory.retire`, `checkout_missing` refusals.

## Slices (riskiest first, one PR)

1. Rust wire + storage: `memory.ls` by ID with in-savepoint repository check,
   `Change` on resolved IDs, peer-route check, revision 57. Service tests green.
2. Page shorthand expansion + page_tests.
3. Schema/fixtures/docs (`docs/server.md:265` row, `docs/orchestration.md:592`
   only if wording names wire fields), `release/unreleased/memory-wire-by-id.md`.
4. Swift mirrors, sheet deletion, fixture test, Desktop screenshot.

## Visual Intent

No visual change: same sheet, same controls from `LoopflowDesign`; the only
difference is the removed checkout-lookup loading state. Hierarchy, density,
color and motion unchanged.

## Placement

Wave flow (from the Task). Upgrade: Desktop, Mobile, CLI and every Machine
server update together; Review pages built before must be rebuilt only if they
stamp `memory.*` operations (stamps now carry `work_id`).
