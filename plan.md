# 8b004d — Move `memory.ls` to `RepositoryId` and tighten wire `MemoryTarget`

Indivisible change: one protocol revision bump (`56 → 57`, `min_revision = 57`),
one PR. Follow-up from 91c11c (#2394) ship-review f1, choice 1a.

## Outcome & demo

Every served `memory.*` read and write addresses a repository and Work by typed
ID (`RepositoryId`, `WorkId`) with no checkout-path discovery on the wire and no
CLI selector enum (`MemoryTarget`) on the protocol:

```text
memory.ls      { repository: RepositoryId, work_id: WorkId, local: bool, retired: bool }
memory.add     { repository: RepositoryId, work_id: WorkId, body: String }
memory.promote { repository: RepositoryId, id: String, target: WorkId | null }   // null = one step up
memory.edit    { repository: RepositoryId, id: String, body: String }            // unchanged
memory.retire  { repository: RepositoryId, id: String }                          // unchanged
```

Desktop's Memory button opens `WorkMemoryView` directly with `(repository,
work.id)`—removing the `repo.path` round-trip and letting notes list, watch,
add, edit, promote, and retire even when the registered checkout folder is
missing on disk.

- **Headless acceptance check:**
  `env $(env | grep '^LF_' | cut -d= -f1 | sed 's/^/-u /') cargo test -p loopflow --lib server::service::served_memory_follows_the_registered_plan_even_without_a_checkout < /dev/null`
  proves `memory.add` and `memory.ls` succeed after the checkout directory is
  deleted (returning the saved note), a foreign `work_id` returns `invalid`
  (never `outcome_unknown` or `unavailable`), a mismatched peer `repository`
  returns `invalid`, and removing the registration returns `not_found` with
  `reason: "checkout_missing"`.
- **Interactive demo (Desktop Dev build):** open a Task's Work page → click the
  Memory button → notes appear without a checkout-lookup step. Remove the
  repository's checkout folder on disk (keeping its registration) and reopen →
  notes still list and edits still save.

## Noun inventory

| Noun | Disposition | Reason / target |
|---|---|---|
| `Read::MemoryList.directory` | **deleted** | Replaced by `repository: RepositoryId` + `work_id: WorkId`; `NOT_YET_BY_ID` drops `("memory.ls", "directory")` (16 → 15). |
| Wire `memory::ListArgs` (Rust) / `MemoryListArgs` (Swift) | **deleted from wire & Swift** | Wire wrapper adding no meaning; `work_id`, `local`, `retired` flatten onto `Read::MemoryList` / `ServedRead.memoryLs`. A private CLI-only `ListArgs` (`#[derive(Clone, Deserialize)]`) stays in `memory.rs` solely for `read_stream::start` on `lf memory ls --subscribe`. |
| `MemoryTarget` (Swift) / wire `memory::Target` / `page/operations.rs` target DSL | **deleted** | Wire and Review pages carry `work_id: WorkId` on `memory.ls`/`memory.add` and required-nullable `target: Option<WorkId>` on `memory.promote`. |
| `WorkMemorySheet`, `WorkMemoryView.directory`, `.target`, and `selected == nil` branches (Swift) | **deleted** | Existed for the `repo.path` pre-fetch and across-repo ambient listing; `WorkMemoryButton` presents `WorkMemoryView(repository:work:name:query:)` directly. |
| `memory::Target` (Rust CLI) | **collapsed (private)** | Private 3-variant enum `Ambient \| Repository \| Work(WorkId)` inside `memory.rs` (`#[derive(Clone, Deserialize)]` for CLI `--subscribe`); drops `pub`, dead `Wave(String)`, `JsonSchema`, `Serialize`, `flags()`, redundant `work_at` lookup, and `page/operations.rs` coupling. |
| `MemoryRepository` (`work_memories.rs`) | **survives** | Storage authority handle `(path, id)` checked atomically inside read savepoints (`list_repository_memory`) and write transactions. |
| `WorkMemoryReading` (`selected: Option<WorkId>`) | **survives** | Shared by served `memory.ls` (always `Some`) and CLI `lf memory ls --json` (which still supports across-repository `null`). |
| `memory::Change<'a>` | **survives (simplified)** | Carries resolved IDs (`Add { owner: &WorkId, .. }`, `Promote { id, target: Option<&WorkId> }`) so `save` becomes synchronous with zero address resolution. |

**Migration-only pieces:** protocol bump `56 → 57` (`min_revision = 57`) and
release note `release/unreleased/memory-wire-by-id.md`. No SQLite migration.

## Source of truth & affected surfaces

- **Canonical record:** `work_memories` and `tasks` / `repository_plans` in
  `loopflow.db`, keyed on the Machine's registered `(path, repository_id)` via
  `work_route::registration` and checked inside a SQLite savepoint/transaction
  by `MemoryRepository`.
- **Rust storage (`rust/loopflow-storage/src/sqlite/work_memories.rs`):**
  - Factor shared savepoint body `read_memory_in(&snapshot, repo, selected, filter)`.
  - Add `SqliteStore::list_repository_memory(MemoryRepository, &WorkId, local, retired)`:
    inside one savepoint, run `repository.check_selected(&snapshot)?`, walk
    `WorkAncestry::new(&snapshot, repository.path).ancestors(selected)?`
    (resolving retired waves in this repository and repository locators), then
    verify `repository.check_owner(&snapshot, repository.path, Some(&resolved))?`.
    This rejects foreign repositories, personal root, and retained Work from an
    earlier repository at the same path with `StoreError::InvalidAuthority`.
  - Confirmed: `change_memory` (`Update::Promote`) already calls
    `promotion_owner` + `repository.check_owner(&tx, &repo, Some(&destination))?`
    inside its `Immediate` transaction.
- **Rust memory command & server boundary (`rust/loopflow/src/lf/commands/memory.rs`):**
  - Add synchronous `list_by_id(store: Option<&SharedStore>, repository: &RepositoryId, work: &WorkId, local: bool, retired: bool) -> Result<MemoryReading>`, called directly by `read_by_id` (no `block_on` overhead) and wrapped in `async move` inside `subscribe_by_id` (resolving `work_route::registration` per read/pull; `remove_registration` fires `store_revision_repository_plans_update` and wakes `Watch::Planning`, surfacing `checkout_missing` on an open subscription).
  - **Probed error-code invariant:** `service.rs` maps read errors with
    `Error::refused(&err, ErrorCode::Unavailable)` (which does not inspect
    `StoreError`) and `Error::written` does not match
    `StoreError::InvalidAuthority` (falling through to `ErrorCode::OutcomeUnknown`!).
    Map `StoreError::InvalidData(msg) | StoreError::InvalidAuthority(msg)` →
    `Error::new(ErrorCode::Invalid, msg)` at the `memory.rs` served boundary
    (both `list_by_id` and `write_repository` / `save`) so foreign owners,
    unresolved owners, and changed selections always return `ErrorCode::Invalid`
    on the wire—never `unavailable` or `outcome_unknown`.
  - Shrink `Target` to a private 3-variant CLI enum (`enum Target { Ambient, Repository, Work(WorkId) }`), dropping `pub`, dead `Wave(String)`, `Serialize`, `JsonSchema`, `flags()`, and the redundant `work_at` lookup on resolved IDs.
  - Reshape `Change` to resolved IDs (`Add { owner: &WorkId, .. }`,
    `Promote { id, target: Option<&WorkId> }`) and make `save(sqlite: &SqliteStore, scope: Scope<'_>, change: Change<'_>) -> Result<MemorySaved>` synchronous; resolve `Target` in `write_cli` before calling `save`. `Scope::Repository` does no address resolution.
  - Keep CLI `lf memory ls` (including ambient across-repository listing and
    `-s`), `add`, `promote`, `search`, `show`, `edit`, `retire` behavior intact.
- **Rust wire & routing (`read.rs`, `write.rs`, `service.rs`, `wire.rs`, `schema.rs`):**
  - `Read::MemoryList { repository: RepositoryId, work_id: WorkId, local: bool, retired: bool }`
    with `Read::memory_repository(&self) -> Option<&RepositoryId>`.
  - Drop `Read::MemoryList` from `Read::directory_mut`.
  - `place_peer_read` (`service.rs:956`): refuse mismatched
    `read.memory_repository() != Some(repository)` with `ErrorCode::Invalid`
    (mirroring `Write::run_here` at `write.rs:259`).
  - `Read::argv` for `MemoryList`: `["--work", work_id, "memory", "ls", "--json", ...]`
    (probed: `lf --work <id> memory ls --json [--subscribe]` handles Task,
    Wave, and Repository IDs identically to `read_by_id` when run from the
    checkout, which `served_reads.rs` already does).
  - `Write::MemoryAdd { repository: RepositoryId, work_id: WorkId, body: String }`
    and `Write::MemoryPromote { repository: RepositoryId, id: String, #[serde(deserialize_with = "Option::deserialize")] target: Option<WorkId> }`.
  - `wire.rs`: `REVISION = 57`, `MIN_REVISION = 57`.
  - `schema.rs`: remove `("memory.ls", "directory")` from `NOT_YET_BY_ID` (16 → 15);
    regenerate `tests/fixtures/dto/server_schema.json` (also drops `$defs/ListArgs`
    and `$defs/Target`).
- **Review page compiler (`rust/loopflow/src/lf/commands/page/operations.rs`):**
  - Keep `data-lf` strictly schema-aligned (partial wire JSON validated directly against `OPERATION_SCHEMAS`—drop `memory::Target` import, delete the post-deserialize `MemoryTarget::Ambient` rewrite block, and do not add a pre-unknown-field-check tagged-object DSL):
    - Work-address resolution: resolve non-`WorkId` strings via `work::lookup(checkout.root, named)` in `work_id`, `parent_id`, and `target` (when `kind == "memory.promote"` and value is a string), failing build with `` `{named}` names no Work here `` on unknown/foreign names.
    - Required-field expansion:
      - `repository` for `memory.*` → `checkout.repository` (missing reports `requires \`repository\``).
      - `work_id` for `memory.add` → page's Work (`SteerTarget::Work { work_id }` → `work_id`; `SteerTarget::Session { .. }` → `repository`; `None` → fails after checking `repository` is present with `requires \`work_id\` because the page's Work is unregistered`).
      - `target` for `memory.promote` → `default_for_schema` fills omitted `target` with `null` (promote one step up, matching `lf memory promote <id>`).
  - `page_grant.rs`: unchanged (`PageTarget::Memory(id) => Some(id) == repository`
    stays store-free so cross-Machine pages do not strip buttons before a Task
    syncs and `a_page_is_granted_nothing_it_did_not_stamp_or_may_not_stamp`
    keeps working; storage enforces `work_id`/`target` membership atomically at
    serve time).
  - `page_tests.rs`: verify omitted `work_id`/`target` expand cleanly, human
    Work addresses resolve (and unknown/foreign names fail `lf page build`),
    explicit foreign `WorkId`s fail at serve time with `invalid` (never
    `outcome_unknown`), and forged stamp test at line 536 uses `work_id`.
- **Swift (`swift/Loopflow/`, `swift/LoopflowMac/`, `swift/LoopflowTests/`):**
  - `ServerProtocol.swift`: `revision = 57`, `minRevision = 57`.
  - `WorkMemory.swift`: delete `MemoryTarget` and `MemoryListArgs`.
  - `RegistryQuery.swift`:
    - `ServedRead.memoryLs(repository: WorkId, workId: WorkId, local: Bool, retired: Bool)`
    - `ServedWrite.memoryAdd(repository: WorkId, workId: WorkId, body: String)`
    - `ServedWrite.memoryPromote(repository: WorkId, id: String, target: WorkId?)`
      (probed: `TaggedFields` emits explicit `null` for `nil`)
    - `watchMemory(repository: WorkId, workId: WorkId)`
  - `WorkMemoryView.swift`: delete `WorkMemorySheet`, `WorkMemoryView.directory`,
    `WorkMemoryView.target`, and dead `selected == nil` branches (in `sharing(_:)`
    and `notes(_:)`); take `work: WorkId` and present `WorkMemoryView` directly
    from `WorkMemoryButton`.
  - `PendingChanges.swift:276`: `.memoryPromote(_, id, _)` matches unchanged.
  - `TaskHTMLView.swift` & `LoopflowiOS`: pass opaque operation JSON; no changes.
  - `WorkMemoryViewTests.swift` & `ServerProtocolTests.swift`: update to new
    initializers and shared DTO fixtures.
- **Fixtures & docs:**
  - `rust/loopflow-execution/tests/fixtures/dto/server/{hello,welcome,status,memory_list,memory_add,memory_promote}.json`
  - `tests/fixtures/dto/server_schema.json`
  - Edited docs (written in `write-docs`): `docs/server.md`,
    `docs/orchestration.md`, `release/unreleased/memory-wire-by-id.md`.
- **Absent / error states:**
  - Unknown or removed registration → `not_found` (`reason: "checkout_missing"`).
  - `work_id` or `promote.target` outside `repository` or unresolved, or
    repository selection changed → `invalid`.
  - Peer read/write `repository` ≠ sender's `repository` → `invalid`.
  - Missing checkout folder on disk with active registration → **succeeds**
    (reads and writes the registered plan).

## Boundaries & security

- **Authority & isolation:** `MemoryRepository::check_selected` +
  `check_owner` run inside the read savepoint / write `Immediate` transaction,
  preventing cross-repository reads/writes and stale-selection leaks at a reused
  path. Peer reads and writes check `repository == sender/peer repository`
  before execution. Page grants continue deriving repository membership from the
  served file's canonical disk path, never the stamp.
- **Compatibility & rollout:** All-or-nothing bump to protocol revision 57;
  older clients receive `incompatible` at handshake. Existing Review pages
  stamping `memory.*` must be rebuilt with `lf page build`.
- **Security review:** Not separately required—no auth, secrets, outbound data,
  or new untrusted inputs change; this tightens existing repository-scoped
  boundaries and drops client-supplied filesystem paths from `memory.ls`.

## What goes

- Delete `WorkMemorySheet`, `WorkMemoryView.directory`, `WorkMemoryView.target`,
  and dead `selected == nil` branches in `sharing(_:)` / `notes(_:)`
  (`swift/LoopflowMac/Views/WorkMemoryView.swift`).
- Delete `MemoryTarget` and `MemoryListArgs`
  (`swift/Loopflow/Models/WorkMemory.swift`).
- Delete `pub` visibility on `ListArgs` and `Target`, dead `Target::Wave(String)`,
  `Target::flags`, `Target`'s `JsonSchema` and `Serialize` derives, redundant
  `work_at` lookup on resolved IDs, `Scope::Repository` address resolution, and
  unnecessary `async`/`block_on` on `save` and `read_by_id`
  (`rust/loopflow/src/lf/commands/memory.rs`).
- Remove `Read::MemoryList` from `Read::directory_mut` (`read.rs`) and
  `("memory.ls", "directory")` from `NOT_YET_BY_ID` (`schema.rs`).
- Delete `memory::Target` import and the post-deserialize `MemoryTarget::Ambient`
  rewrite block in `page/operations.rs:186-200`.
- **Exclusions (must stay):** `memory.budget` still takes `directory` (reads
  checkout files/config via `ContextBudgets::load` and `gather_documents_with_walk`);
  CLI `lf memory ls` across-repository mode (`selected: null`); schema-aligned
  Review page shorthand (omitted `repository`/`work_id`/`target` and Work-address
  resolution); `memory.edit`/`memory.retire` wire shapes; `checkout_missing`
  refusal shape.

## Passes

Land as one coherent PR in four ordered passes, starting with the core
wire/storage contract:

1. **Storage + Rust wire + peer/service invariants:** Add
   `SqliteStore::list_repository_memory`, synchronous `memory::{list_by_id, read_by_id, save}`,
   `subscribe_by_id`, private 3-variant `Target`, `Change` on resolved IDs,
   `StoreError::InvalidAuthority` → `ErrorCode::Invalid` mapping,
   `Read::MemoryList` / `Write::MemoryAdd` / `Write::MemoryPromote` shapes,
   `place_peer_read` repository check, and revision `57`. Update and run
   `cargo test -p loopflow-storage --lib work_memories::` and
   `cargo test -p loopflow --lib server::service::`.
2. **Review page shorthand + tests:** Expand omitted `work_id` (page's Work) on
   `memory.add`, let `default_for_schema` fill omitted `target` with `null` on
   `memory.promote`, resolve Work addresses in `memory.promote.target` via
   `work::lookup`, drop `memory::Target` from `page/operations.rs`, update unit
   tests and `page_tests.rs`, and update `served_reads.rs`. Run
   `cargo test -p loopflow --lib lf::commands::page::`,
   `cargo test -p loopflow --test page_tests`, and
   `cargo test -p loopflow --test served_reads`.
3. **Schema, fixtures, docs, and release note:** Update `NOT_YET_BY_ID`,
   regenerate `tests/fixtures/dto/server_schema.json`, rewrite server DTO
   fixtures (`hello`, `welcome`, `status`, `memory_{list,add,promote}`), update
   `docs/server.md` and `docs/orchestration.md` (documenting `work_id` and
   `target` shorthand in place of `{"kind":"ambient"}`), and add
   `release/unreleased/memory-wire-by-id.md`. Run
   `cargo test -p loopflow --lib server::schema::`.
4. **Swift mirrors, `WorkMemorySheet` deletion, and visual check:** Bump
   `ServerProtocol` to `57`, update `WorkMemory.swift`, `RegistryQuery.swift`,
   `WorkMemoryView.swift` (including dead `selected == nil` cleanup),
   `WorkMemoryViewTests.swift`, and `ServerProtocolTests.swift`. Run Swift tests
   (`ServerProtocolTests`, `WorkMemoryViewTests`) and inspect Desktop screenshots
   of the Memory sheet.

## Deferred findings

- **Legacy `target: {"kind":…}` compatibility shim in `page/operations.rs` (reversible alternative):**
  Concept review dropped the deleted `MemoryTarget` tagged-object JSON syntax from
  `page/operations.rs` in favor of pure schema-aligned shorthand (omitted `work_id`
  → page's Work, omitted `target` → `null`, human Work addresses resolved via
  `work::lookup`). Zero `.page.html` files or skills use the old tagged-object
  syntax and revision 57 already requires rebuilding pages. If authoring a button
  on a Task page that saves to the repository root without pasting `repo_…` proves
  needed later, adding a compiler-only shorthand is local and reversible.
- **Cross-checkout CLI `lf memory` (separate outcome):**
  Served `memory.*` now runs without a checkout directory on disk, while CLI
  `lf memory …` still discovers the repository from `cwd` (so `Read::argv` for
  `MemoryList` matches CLI only when run inside the checkout). Out of scope until
  a real CLI workflow needs `lf memory` outside a checkout.

## Visual Intent

- **Chrome budget:** No new chrome. Removes the transient `WorkMemorySheet`
  loading wrapper (`repo.path` fetch) so `WorkMemoryButton` presents
  `WorkMemoryView` directly with its existing single header row (`Memory`, Work
  title, `Add note`, `Done`).
- **Hierarchy:** Unchanged (`Typography.lede` heading > `Typography.text` note
  bodies > `Typography.meta` owner/relation and delivery status).
- **Surfaces and themes:** Reuses existing `LoopflowDesign` primitives
  (`LoopflowButtonStyle`, `InputField`, `InlineCallout`, `NoticeView`,
  `.ground(\.background)`); zero custom colors or badges added.
- **Visual verification:** Run `uv run python scripts/loopflow-dev.py screenshots`
  on the `desktop` flow and inspect rendered PNGs of the Memory sheet across
  `Loopflow Dark`, `Loopflow Light`, and `Terracotta` to confirm identical
  layout with no regressions.
