# 91c11c — Unify directory resolution for Review page `data-lf` operations

Replace the three checkout-resolution rules across local Desktop, remote Desktop
(`localDirectoryOverride`), and Mobile — plus browser loopback's untrusted
`#lf-page` `directory` stamp — with one host-owned repository rule:
served `memory.*` writes name a portable `RepositoryId`, the serving Machine
resolves its own registered repository plan directly from SQLite, and loopback
derives its checkout root and repository from the served file's canonical path
on disk. Indivisible change, one PR (wire revision 55 → 56, compiler, grant,
and bridges move together).

## Outcome & demo

**Outcome:** Every Review page `data-lf` operation is host-portable. Clients send
stamped operations verbatim with zero path rewriting:
- On **Mobile**, opening a Review page from a Workspace on Machine B while paired
  to Machine A and pressing a `memory.*` button succeeds on Machine A (previously
  failed with `"Memory changes require a repository checkout"` because Machine B's
  path did not exist on A).
- On **Desktop**, an `ambient` `memory.add` button on a remote Task's Review page
  files to that Task rather than drifting to the local main checkout's repository.
- Desktop's `localDirectoryOverride` hack and `files.machine == store.localMachineId`
  branch in `WorkReviewView` are deleted.

**Interactive demo:** On Mobile paired to a Mac, open a Task's Review page from a
Workspace on another Machine, press a `memory.add` button, and confirm. The
receipt reads `memory.add → mem_…`, and the note appears under that Task in
Desktop's Memory sheet. On Desktop, press an `ambient` `memory.add` button on a
remote Task's page; the note files under that Task, not the repository.

**Headless acceptance check:**
```bash
env $(env | grep '^LF_' | cut -d= -f1 | sed 's/^/-u /') \
  cargo test -p loopflow --lib page::operations:: \
  && env $(env | grep '^LF_' | cut -d= -f1 | sed 's/^/-u /') \
  cargo test -p loopflow --lib server::page_grant:: \
  && env $(env | grep '^LF_' | cut -d= -f1 | sed 's/^/-u /') \
  cargo test -p loopflow --lib served_memory_requires_a_registered_repository \
  && env $(env | grep '^LF_' | cut -d= -f1 | sed 's/^/-u /') \
  cargo test -p loopflow --test page_tests repository_page_memory \
  && swift test --package-path swift --filter 'ServerProtocolTests|PendingChangesTests|WorkMemoryViewTests' < /dev/null
```

## Noun inventory

| Noun | Disposition | Reason |
|---|---|---|
| `Write::Memory{Add,Edit,Promote,Retire}.directory` | **deleted** | Replaced by `repository: RepositoryId` so clients never name a Machine-local path. |
| `Write::Memory{Add,Edit,Promote,Retire}.repository` | **survives** (replaces `directory`) | Portable `RepositoryId` (`repo_<hex>`); serving Machine resolves its registered SQLite channel path via `store.sqlite.repository_checkout_record`. |
| `TaskHTMLBridge.localDirectoryOverride` & `LoopflowScriptMessageHandler.localDirectoryOverride` | **deleted** | Desktop-only path-rewriting workaround for remote pages; unnecessary once wire carries `repository`. |
| `WorkReviewView.reader` `local` check & unused `workspace` param | **deleted** | Only existed to feed `localDirectoryOverride`. |
| `compile_operation` `"directory"` fill branch | **deleted** | No grantable `data-lf` operation takes `directory` anymore. |
| `Checkout.memory_target` (`operations.rs`) | **deleted** (derived) | Derived from existing `(checkout.repository, checkout.steer)` via a small helper; fails at build when the page's Work is unregistered instead of stamping a dead fallback. |
| `declared` `directory: &Path` param (`page_grant.rs`) | **deleted** | Structural check stays I/O-free; repository containment moves to `in_repository`, matching `work.create`/`work.update`. |
| `in_repository` (`page_grant.rs`) | **survives** (extended to `memory.*`) | Single repository-containment gate shared by build (`operations::expand`) and grant (`PageActions::from_html`). |
| `PageActions.directory` (`#lf-page` stamp) | **deleted** | Replaced by server-side `PageGrant.checkout` derived from the served file's canonical `path` via `working_directory_in(path.parent())`; removes Machine-local paths from `#lf-page` and closes the cross-repository loopback bypass when `stamp.directory` is forged. |
| `PageGrant.checkout` (`loopback.rs`) | **survives** (server-side only) | Holds the verified checkout root derived from the served file's canonical `path` for `.lf/scratch/` image verification and `POST /<token>/attachments`; never read from HTML. |
| `Scope::Repository` without `directory` (`memory.rs`) | **collapsed** | `Scope::Cli { directory, repo }` keeps cwd selection; `Scope::Repository(MemoryRepository)` carries no cwd, making served ambient-cwd drift unrepresentable. |
| `ServedWrite.memory*{directory:}` (Swift) | **deleted** | Renamed to `(repository: String)` matching Rust wire. |
| `WorkMemoryView.repository` (Swift) | **survives** (new param alongside `directory`) | `WorkMemorySheet` already holds `repository: WorkId`; writes pass `repository.rawValue`, while `directory` stays only for `watchMemory(directory:)` reads. |
| `runtime.js` `const directory` & `"directory"` skip entry | **deleted** | Unused variable removed; skip list replaces `"directory"` with `"repository"` so summaries stay quiet. |
| `watchMemory(directory:)` / `Read::MemoryList.directory` | **survives** (out of scope) | Read path; left untouched here (optional follow-up to remove `WorkMemorySheet`'s `repositoryPath` lookup). |

*Migration-only pieces:* None (no SQLite schema migration; wire protocol revision
bumps 55 → 56 with exact-match enforcement and a release note in
`release/unreleased/page-operations-repository.md`).

## Source of truth & affected surfaces

**Canonical rule:** Memory is SQLite planning data, not a checkout filesystem
mutation. `memory::write_repository(repository, change)` opens the existing
store once, reads `store.sqlite.repository_checkout_record(repository)` (requiring
an active, non-removed registration; returning `checkout_refusal` when absent or
removed, without requiring `Path::is_dir()` on disk), and runs inside
`Scope::Repository` with no cwd lookup. On browser loopback, `PageGrant::read(path)`
derives its checkout root and `repository_work(&root)` strictly from the served
file's canonical `path` on disk — never from `#lf-page`.

| Surface / Carrier | How `memory.*` executes | Absent / Error states |
|---|---|---|
| **Loopback browser** (`lf page show` → `/<token>/machine`) | `PageGrant::read(path)` derives `root = working_directory_in(path.parent())` (verified `path.starts_with(&root)`), computes `repository_work(&root)`, and passes it to `PageActions::from_html(&bytes, repository.as_ref())` which validates shape via `declared` and confines via `in_repository`. `allows()` matches stamped JSON. | File outside a Git checkout → no actions, no uploads, no scratch images. Forged `repository` != served file's repository (even with forged `directory` in `#lf-page`) → stripped at grant, refused as `invalid`. Unplanned repo at build → `lf page build` fails with ``requires `repository` ``. Pre-rev-56 page with `directory` → fails strict `Operation` deserialization (`invalid`). |
| **Desktop local & remote** (`TaskHTMLView.swift` → local Unix socket) | Sends stamped `operation` verbatim after native `NSAlert` confirmation; local server resolves `repository_checkout_record(&repository)` in SQLite. | Repository not registered or removed locally → `ErrorCode::NotFound` (`checkout_missing` refusal from `checkout_refusal`). |
| **Mobile local & remote** (`MobileReviewPage.swift` → paired Machine Tailscale WS) | No code change; sends stamped `operation` verbatim after SwiftUI alert confirmation; paired Machine resolves its own registered plan via `repository_checkout_record(&repository)`. | Paired Machine has no active registration for `repository` → `ErrorCode::NotFound` (`checkout_missing`). |
| **Desktop Memory sheet** (`WorkMemoryView.swift`) | `WorkMemorySheet` passes `repository: WorkId` into `WorkMemoryView`; writes send `.memory{Add,Edit,Promote,Retire}(repository: repository.rawValue, …)`. `watchMemory(directory:)` read stays unchanged. | Same `NotFound` / `Invalid` notices via `PendingChanges`. |
| **Forwarded peer writes** (`Write::run_here`) | Refuses `repository != &sender.repository` with `ErrorCode::Invalid`; otherwise executes in receiver's registered plan via `write_repository`. | Mismatched peer repository → `ErrorCode::Invalid` (never silently overwritten). |
| **CLI** (`lf memory add/edit/promote/retire`) | Uses `write_cli` (`Scope::Cli`), unchanged; ambient `lf memory add` still selects execution Work from `cwd`. | Unchanged. |

**Ambient semantics verified across all four `memory.*` operations:**
- `memory.edit` / `memory.retire`: prefix lookup in `Scope::Repository` — never reads checkout.
- `memory.promote`: `target: ambient` means "one step up" (`destination = None`) — never reads checkout, and **must not** be rewritten by the page compiler. Explicit `task`/`wave`/`repository` resolves via `work_at(repo.path, address)` / `repo.id`.
- `memory.add`: the only operation whose `ambient` depended on checkout. At page build, `target: ambient` (or omitted `target`) is derived from `(checkout.repository, checkout.steer)`: `SteerTarget::Work { work_id }` equal to `repository` → `Target::Repository`; any other `SteerTarget::Work { work_id }` → `Target::Task(work_id)`; `SteerTarget::Session` with `repository.is_some()` → `Target::Repository`; `None` (unregistered Task/Wave) → build fails with ``requires `target` ``. On a direct served `memory.add` with `target: ambient`, `Scope::Repository` maps `Ambient` directly to `repo.id` without calling `select_owner` with a stand-in `cwd`.

**Additional verified callsites & invariants:**
- `rust/loopflow/src/server/schema.rs`: `current_operations_name_each_id_one_way` shrinks `NOT_YET_BY_ID` from 20 → 16 by dropping the four `("memory.*", "directory")` entries.
- `rust/loopflow/tests/served_reads.rs`: `spelled()` is not called for `Write::Memory*` (covered by `a_memory_watch_follows_served_edits_promotions_and_retirement`); match `Write::WorkCreate`/`Write::WorkUpdate` with `unreachable!("names no checkout; covered by memory watch test")` (note: `--repository` is not a CLI flag; `Cli.repository` is `#[arg(skip)]`).
- `rust/loopflow/src/lf/commands/page/operations.rs`: scope `if field == "target"` by `kind` (`"steer.send"` fills `checkout.steer`; `"memory.add"` fills derived ambient target; `"memory.promote"` leaves missing so explicit `target` is required). Fixes latent bug where omitting `target` on `memory.add` inserted a `SteerTarget`.

## Boundaries & security

- **Latency & I/O:** `declared` becomes pure in-memory (no filesystem or SQLite calls per request); `PageGrant::read(path)` derives `root = working_directory_in(path.parent())` and performs one `repository_work(&root)` lookup at grant minting, and `in_repository` checks `RepositoryId` equality in memory. `memory::write_repository` opens SQLite once and performs zero `Path::is_dir()` disk checks.
- **Grant containment:** `PageGrant::read` never trusts `#lf-page` for its checkout or repository — it derives both from the served file's canonical `path` on disk. A forged `#lf-page` stamp naming another repository's `RepositoryId` (even paired with a forged `directory` field) is stripped by `PageActions::from_html` and rejected on `/<token>/machine`. Verified by unit test on `in_repository` and e2e test in `page_tests.rs` (`foreign_actions` with forged `directory` + foreign `memory.add`).
- **Peer isolation:** `Write::run_here` refuses any forwarded `memory.*` whose `repository != sender.repository` with `ErrorCode::Invalid`, preventing cross-repository writes from a peer frame.
- **No new auth, secrets, outbound telemetry, or Mobile/Tailscale auth changes.** Mobile still runs `data-lf` operations over the existing authenticated Tailscale WebSocket after explicit alert confirmation, with the same server-side repository containment (`MemoryLookup::Prefix(repo, …)` blocks Personal Work and foreign repos). `lf security-review` is not required beyond the grant/peer tests above.
- **Compatibility boundary:** Protocol revision bumps `55 → 56` (`REVISION = 56`, `MIN_REVISION = 56` in Rust and Swift). Clients on rev 55 receive `incompatible`. Previously compiled Review pages whose `memory.*` buttons carry `directory` fail strict wire deserialization (`invalid`) until rebuilt with `lf page build`.

## Visual Intent

Pure bridge, wire, and compiler plumbing — **zero layout, typography, spacing,
color, or visual hierarchy changes** across Desktop and Mobile.

- **Chrome budget:** Unchanged. `WorkReviewView`, `TaskHTMLView`, `MobileReviewPage`, and `WorkMemoryView` add no headers, strips, buttons, or chrome; confirmation dialogs (`NSAlert` on Desktop, `.alert` on Mobile) keep the same layout (their JSON preview now displays `"repository": "repo_…"` instead of `"directory": "/…"`).
- **Hierarchy:** Unchanged (`Heading > Content > Control/Metadata` and `sidebarFirstControl.minY == topRowStage.minY` untouched).
- **Surfaces and themes:** Unchanged (`LoopflowDesign` primitives untouched across all 24 themes).
- **Visual verification:** Because `swift/LoopflowMac/` files are edited on the `desktop` flow, run `uv run python scripts/loopflow-dev.py screenshots` (or affected `WorkMemoryView` / `WorkReviewView` snapshots) and inspect PNGs across `Loopflow Dark`, `Loopflow Light`, and `Terracotta` to confirm zero visual regression before publishing.

## What goes

**Deleted in this change:**
- `directory: PathBuf` from `Write::MemoryAdd`, `MemoryEdit`, `MemoryPromote`, `MemoryRetire` and their four arms in `directory_of!` (`rust/loopflow/src/lf/commands/write.rs`).
- `directory: &Path` parameter on `save` (moved inside `Scope::Cli`) and `write_repository` (`rust/loopflow/src/lf/commands/memory.rs`).
- `if field == "directory"` fill branch in `compile_operation` (`rust/loopflow/src/lf/commands/page/operations.rs`).
- `directory: PathBuf` from `PageActions` / `#lf-page` (`rust/loopflow/src/server/page_grant.rs`, `rust/loopflow/src/lf/commands/page/build.rs`); replaced by server-side `PageGrant.checkout` derived from the served file's canonical `path` (`rust/loopflow/src/server/loopback.rs`).
- `directory: &Path` parameter and `value["directory"]` check in `declared` (`rust/loopflow/src/server/page_grant.rs`).
- Four `("memory.{add,edit,promote,retire}", "directory")` entries in `NOT_YET_BY_ID` (`rust/loopflow/src/server/schema.rs`).
- `TaskHTMLBridge.localDirectoryOverride`, `LoopflowScriptMessageHandler.localDirectoryOverride`, and the `fields["directory"]` rewrite (`swift/LoopflowMac/Views/TaskHTMLView.swift`).
- `let local = files.machine == store.localMachineId`, `localDirectoryOverride` closure, and unused `workspace: Workspace?` parameter on `WorkReviewView.reader` (`swift/LoopflowMac/Work/WorkReviewView.swift`).
- Unused `const directory` and `"directory"` skip entry in `summarizeOperation` (`rust/loopflow-definitions/src/builtins/page/runtime.js`).

**Explicitly excluded:**
- `Read::MemoryList` / `watchMemory(directory:)` and `Read::MemoryBudget` stay on `directory` (see `## Deferred findings`).
- CLI `Scope::Cli` cwd-based ambient resolution stays.
- Desktop continues sending remote Review page operations to the local server (memory syncs via plan carriers; see `.lf/scratch/questions.md`).

## Passes

### Pass 1 — Wire, `memory::write_repository`, peer check, fixtures, and Rust server tests
Riskiest slice: changes wire contract and `Scope::Repository` ambient semantics.
- `rust/loopflow-execution/src/machine/wire.rs`: bump `REVISION` and `MIN_REVISION` 55 → 56.
- `rust/loopflow/src/lf/commands/write.rs`: swap `directory: PathBuf` → `repository: RepositoryId` on `MemoryAdd`/`MemoryEdit`/`MemoryPromote`/`MemoryRetire`, drop from `directory_of!`, call `memory::write_repository(repository, …)`, refuse `repository != &sender.repository` with `ErrorCode::Invalid` in `run_here`.
- `rust/loopflow/src/lf/commands/memory.rs`: take `&RepositoryId` in `write_repository`, open `open_existing_store()` once, resolve active non-removed `record.path` from `store.sqlite.repository_checkout_record(repository)?` (returning `checkout_refusal` when absent or removed, no `Path::is_dir()` disk check), drop `directory` from `Scope::Repository` in `save`, map `Scope::Repository` + `Change::Add` + `Target::Ambient` directly to `repo.id`.
- `rust/loopflow/src/server/schema.rs`: shrink `NOT_YET_BY_ID` (20 → 16).
- Fixtures: update `rust/loopflow-execution/tests/fixtures/dto/server/{memory_add,memory_edit,memory_promote,memory_retire,hello,welcome,status}.json` and regenerate `tests/fixtures/dto/server_schema.json`.
- Tests: update `rust/loopflow/src/server/service.rs` (`served_memory_requires_a_registered_repository_even_without_a_page_grant` and `a_memory_watch_follows_served_edits_promotions_and_retirement`), `rust/loopflow/tests/served_reads.rs` (`spelled()` matches `WorkCreate`/`WorkUpdate` with `unreachable!`), and add tests for: (a) served `memory.add` with `Target::Ambient` files to repository without reading cwd, (b) `write_repository` succeeds on an active registered plan without a live directory on disk and refuses removed/unknown repositories with `NotFound` (`checkout_missing`), (c) `run_here` runs forwarded `memory.add` in receiver's registered plan and refuses mismatched `repository != sender.repository` with `Invalid`.

### Pass 2 — Page compiler, page grant, loopback checkout derivation, and `page_tests` e2e
- `rust/loopflow/src/lf/commands/page/build.rs` & `operations.rs`: remove `directory` from `PageActions` stamp; drop `"directory"` fill; fill `"repository"` from `checkout.repository`; derive `memory.add` ambient target directly from `(checkout.repository, checkout.steer)` (no new field on `Checkout`; fail at build when the page's Work is unregistered); scope `"target"` fill by `kind` while preserving `memory.promote` `target: ambient`.
- `rust/loopflow/src/server/page_grant.rs` & `rust/loopflow/src/server/loopback.rs`: delete `PageActions.directory`; have `PageGrant::read(path)` derive `checkout = working_directory_in(path.parent())` (canonicalized, verified `path.starts_with(&root)`), pass `repository_work(&root).as_ref()` into `PageActions::from_html(&bytes, repository)`, and store `checkout: Option<PathBuf>` on `PageGrant` for scratch images and `handle_attachment`; drop `directory` from `declared` and enforce `memory.*` repository match in `in_repository`.
- Tests: unit tests in `operations.rs` (ambient & omitted `memory.add` freeze to Task/Wave/Repository/Session, unregistered Task fails at build, `memory.promote` ambient stays `ambient`, unplanned checkout fails with ``requires `repository` ``) and `page_grant.rs` (`in_repository` accepts matching repo and rejects foreign/absent repo); update `rust/loopflow/tests/page_tests.rs` (`repository_page_memory` asserts `repository`, no `directory` on operations or `#lf-page`, plus add forged `stamp["directory"]` and foreign `memory.add` to `foreign_actions` check).

### Pass 3 — Swift protocol, mirrors, bridge deletion, and builds
- `swift/Loopflow/Services/ServerProtocol.swift`: bump `revision` and `minRevision` 55 → 56.
- `swift/Loopflow/Services/RegistryQuery.swift`: update `ServedWrite.memory{Add,Edit,Promote,Retire}` to `(repository:)`.
- `swift/LoopflowMac/Views/WorkMemoryView.swift`: pass `repository: WorkId` from `WorkMemorySheet` into `WorkMemoryView`; send `repository.rawValue` on writes, keep `directory` for `watchMemory` reads.
- `swift/LoopflowMac/Views/TaskHTMLView.swift` & `swift/LoopflowMac/Work/WorkReviewView.swift`: delete `localDirectoryOverride`, `local` check, and unused `workspace` parameter on `reader`.
- `swift/LoopflowTests/{ServerProtocolTests,PendingChangesTests,WorkMemoryViewTests}.swift`: update for `repository:` and run `swift test` plus build `LoopflowMac` and `LoopflowiOS`.

### Pass 4 — Runtime cleanup, docs, release note, and smoke check
- `rust/loopflow-definitions/src/builtins/page/runtime.js`: remove unused `const directory`, replace `"directory"` with `"repository"` in `summarizeOperation`.
- Docs edited in place (written pre-implementation):
  - `docs/orchestration.md`: updated `#lf-page` stamp description (removed `checkout`), added `repository` injection and cross-Machine / ambient `memory.add` & `memory.promote` behavior with a `memory.add` example.
  - `docs/security.md`: updated loopback attachment and WebSocket isolation rules to reflect server-side checkout and repository derivation from the served file's canonical path (not `#lf-page`).
  - `docs/server.md`: bumped protocol revision reference to 56, documented `memory.{add,edit,retire,promote}` taking `repository` (`RepositoryId`), and noted loopback repository confinement from disk.
  - `docs/surfaces.md`: noted native confirmation dialog on both Desktop and Mobile for direct action buttons.
  - `release/unreleased/page-operations-repository.md`: documented protocol revision 56 exact-match requirement, `memory.*` `repository` wire change, `#lf-page` `directory` removal, and rebuilding pre-rev-56 Review pages.
- Smoke-compile a scratch `.page.html` with `lf page build` (including an ambient `memory.add` button) and inspect `#lf-page` JSON to verify `repository` is stamped, `directory` is absent from both `#lf-page` and its operations, and `target` is frozen to the Task's `WorkId`.

## Deferred findings

For `ship-review` (separate outcomes, not blocking 91c11c):

1. **`Read::MemoryList` (`memory.ls`) still takes `directory: PathBuf`:** Leaves `WorkMemoryView` carrying both `directory` (for `watchMemory`) and `repository` (for writes) and preserves the 30-line `WorkMemorySheet` wrapper whose only job is calling `query.repositoryPath(repository.rawValue)`. Moving `Read::MemoryList` to `repository: RepositoryId` would delete `WorkMemorySheet` and `WorkMemoryView.directory` and remove `memory.ls` from `NOT_YET_BY_ID` (20 → 15), avoiding a future `56 → 57` exact-match protocol bump, at the cost of expanding 91c11c into `read.rs`, `memory::read_list`/`subscribe_list`, `served_reads_match_cli`, and `WorkMemorySheet`.
2. **`MemoryTarget` wire simplification:** On the wire, `MemoryTarget::Wave(String)` and `MemoryTarget::Task(String)` execute the identical `work_at` lookup, while `MemoryTarget::Ambient` carries three different meanings across CLI, served `memory.add`, and `memory.promote`. A separate follow-up can collapse wire `memory.add` to `work_id: WorkId` and `memory.promote` to `target: Option<WorkId>` while letting `page/operations.rs` expand shorthand authoring JSON.
3. **Note (retained locators):** Passing a retained non-selected `RepositoryId` (`repository_plans.selected = 0`) to `memory.*` fails with `InvalidAuthority("Repository selection changed")` from `MemoryRepository::check_selected`, which is intentional isolation across re-bound plans.
