# Reconnect a moved checkout in one click (a21d45)

Follow-up to PR #2248 (`e3ee0a`). One PR across Rust (`loopflow-model`, `loopflow-execution`, `loopflow`) and Desktop (`Loopflow`, `LoopflowMac`), plus tests, fixtures, docs, and release note.

## Outcome & demo

When a tracked checkout inside a Machine's portfolio folder (`repo_root`, default `~/src`) is renamed or moved (e.g. `mv ~/src/payments ~/src/payments-api`), `machine.state` reports the moved checkout's canonical path in `found_at` on the missing `RepositoryRegistration` and names it in `sentence` (`Checkout missing at ~/src/payments. Found at ~/src/payments-api.`). In Desktop **Go → Repositories** (**Setup → Checkouts** and the set-aside footer), both local and peer missing rows offer one-click **Reconnect** instead of requiring a folder picker or typed path.

**Live demo (two Machines):** On a connected peer, `mv ~/src/payments ~/src/payments-api`. In Desktop **Go → Repositories → Setup → Checkouts**, the peer row reads `Checkout missing at …/payments. Found at …/payments-api.` with **Reconnect**. One click reattaches the checkout to its existing repository ID and Work history with no typing.

Make a fresh rename for the demo. Renames older than the locator took a new identity (`~/src/cadenza` → `~/src/kata` on the live Machine: `kata`'s locator names its own ID), so those rows correctly show no `Found at` and keep **Remove**.

**Headless acceptance check:**
In a temporary `LF_HOME` with `repo_root` pointing at a persistent temp folder, register a repo, `mv` it to a sibling name under `repo_root`, and run:

```bash
lf machine state --json | jq '.machines[].reading.value.repositories[] | select(.standing=="checkout_missing")'
```

Verify `found_at` contains the new canonical path and `sentence` ends with `Found at <new-path>.`. Then run `portfolio.set` `relocate` (or `lf repo --relocate <id>` inside the moved folder) and verify `standing` returns to `"current"` and `found_at` is `[]`.

Unit & contract gates:

```bash
env $(env | grep '^LF_' | cut -d= -f1 | sed 's/^/-u /') \
  cargo test -p loopflow-model --lib contract:: < /dev/null
env $(env | grep '^LF_' | cut -d= -f1 | sed 's/^/-u /') \
  cargo test -p loopflow-execution --lib ops::machine_state:: < /dev/null
env $(env | grep '^LF_' | cut -d= -f1 | sed 's/^/-u /') \
  cargo test -p loopflow-execution --lib repository::location:: < /dev/null
env $(env | grep '^LF_' | cut -d= -f1 | sed 's/^/-u /') \
  cargo test -p loopflow-execution --lib portfolio:: < /dev/null
```

## Noun inventory

| Noun | Disposition | Reason / target |
|---|---|---|
| `RepositoryRegistration.found_at` | **survives** (new required field: `Vec<String>`; named `candidates` in the Task title) | Named for the sentence beside it (`Found at …`): a locator match is the proof the CLI already accepts silently, not a guess. Carries canonical moved-checkout paths discovered on a Machine so Desktop can submit `.relocate` on a peer without disk access. Plain `Vec<String>` like `path`; no wrapper struct until a second per-candidate fact exists. |
| `CandidateCheckout` (wrapper struct) | **deleted** (not introduced) | No per-candidate metadata beyond canonical path; plain `String` matches `RepositoryRegistration.path`. |
| `RepositoryRegistration.sentence` | **survives** (reshaped) | Carries `Checkout missing at <old>. Found at <new>.` (`Found at A and B.` / `A, B and C.`) once in Rust so CLI (`lf work ls --all`), Desktop **Portfolio → All records**, and Mobile display the finding with no client logic. |
| `location::moved_checkouts` | **survives** (new `pub(crate)` fn) | Observed read-only scan of immediate children of `repo_root`, mapping Git locator `RepositoryId` → sorted canonical paths, with zero Git subprocesses. |
| `portfolio::discovery_root` | **survives** (new `pub(crate)` fn) | Resolves `repo_root` (default `~/src`) via `observe` from `config.yaml`, shared with `portfolio::reading` so discovery and portfolio cannot drift. |
| `portfolio.set` `relocate` action | **survives** (reused as-is) | Already routes to local or peer (`machine`), re-proves the move under `lock_locator`, repairs Git worktrees, and moves all `repository_plans` rows at the old path together. |
| `location::reconcile_locked` | **survives** (bug fixed) | Confirmed by probe: currently compares `locator != id` and `source_locator == Some(id)` by single ID instead of shared `repository_plans.repo` address, which rejects relocating a selected ID whose `.git` locator still holds an earlier ID at the same path (and misses a live original carrying an earlier locator). Fix both checks to compare `store.repository_path`. |
| `RepositoryStage.untracked` | **survives** (reshaped) | One folder gets one noun: a folder whose locator names a missing registration is that registration's `found_at`; every other unregistered folder stays untracked. Today a moved local folder is offered under **Add them**, which reconnects by locator but also pins it as an explicit entry (`Add` extends `paths` in folder mode); excluding local `found_at` routes it to **Reconnect** (`relocate`), which does not. |
| **Reconnect** (button) | **survives** (new label, no new write) | Submits the same `relocate` as **Locate…** with the path the Machine found. |
| A `moved` standing | **deleted** (not introduced) | Derived: `checkout_missing` with non-empty `found_at`. |
| **Locate…** (picker + peer path field) | **survives** | Required when a checkout moved outside `repo_root` or lost its `.git` locator. |
| Protocol revision `38` (`REVISION` / `MIN_REVISION`) | **survives** (bumped 37 → 38) | Matches #2243 (`a8bf9d672`): `RepositoryRegistration` rejects unknown and absent keys (`deny_unknown_fields` / `contractFields`), so bumping to 38 makes un-updated peers report `incompatible` instead of failing JSON decode. |

No SQLite migration, no new table, no store write.

## Source of truth & affected surfaces

- **Canonical records:**
  - `repository_plans` (SQLite, read via `SqliteStore::repository_plan_facts`) holds every registered `(id, repo, selected_instead, removed_at)` on the Machine.
  - `<checkout>/.git/loopflow/<machine-id>/loopflow-repository` holds the Machine's Git locator `RepositoryId`.
  - `<LF_HOME>/config.yaml` (`repo_root`, default `~/src`) defines the scan folder.
- **Producer:** `rust/loopflow-execution/src/ops/machine_state.rs::repository_registrations`
  - Computes `(standing, sentence)` for every plan row first.
  - **Skip:** if no registration has `standing == RegistrationStanding::CheckoutMissing`, there is nothing to match and the scan is not run. This is a guard, not the common case: the live fleet carries 11 permanent `checkout_missing` rows across both Machines (deleted QA repos, removed worktrees), so expect the scan on every recompute.
  - **Scan (the normal path):** resolves `root = portfolio::discovery_root(home)` and `machine = store.saved_local_machine()?.id` (read-only SQLite query — works on `open_read_only_validated` stores). Collects `registered: BTreeSet<PathBuf>` from every `plan.path` (plus its canonical path via `observe::try_canonicalize` when present on disk). Calls `location::moved_checkouts(&root, &machine, &registered)`.
  - **Matching rule:** a folder is a candidate for a missing registration at path `P` iff all hold:
    1. Non-hidden immediate child of `root` (both folder and manual portfolio modes).
    2. Neither the entry nor its `observe::try_canonicalize` path is in `registered` (already-registered entries are skipped before statting `.git` or reading the locator).
    3. `<canonical>/.git` is a directory (`observe::try_is_dir` — linked worktrees have a `.git` file and never qualify).
    4. `<canonical>/.git/loopflow/<machine-id>/loopflow-repository` reads cleanly via `observe::file_bytes(&path, 128)` (size ≤ 128) and parses as a `RepositoryId` whose `repository_plans.repo` equals `P` (covering both the selected ID and any earlier ID registered at `P`).
    5. The registration at `P` is `CheckoutMissing` (never `Current`, `EarlierId`, `NotSelected`, or `Temporary`).
  - Canonical paths are deduplicated and lexicographically sorted as UTF-8 strings.
  - `location::missing_sentence(path, &found_at)` formats:
    - `[]` → `Checkout missing at {path}.`
    - `[a]` → `Checkout missing at {path}. Found at {a}.`
    - `[rest @ .., last]` → `Checkout missing at {path}. Found at {} and {last}.` (`rest.join(", ")`, matching `task_graph.rs`).
- **Absent / error semantics:**
  - Unreadable `config.yaml`, missing/unreadable `repo_root`, unreadable child, symlink loop, missing/oversized/malformed locator, or missing local machine record yields no candidates for that entry and never fails `machine.state`.
  - `found_at: []` means "no matching locator found in `repo_root`", never "absent from this Machine".
  - `found_at` is evidence only; a served read never writes or reconnects. `portfolio.set` `relocate` retains sole write authority.
- **Affected consumers (across sibling hosts & surfaces):**
  - **Local Mac & peer Machines (SSH / Tailscale):** both run `repository_registrations` locally on their own disk and return `RepositoryRegistration` through `machine.state` / `machines.state`.
  - **Desktop **Go → Repositories** (`RepositoryCheckout`, `MissingCheckouts`, `RepositoriesStore`):**
    - 1 candidate: trailing controls show **Reconnect**, **Locate…**, **Remove** (all `.quiet`; disabled when `store.changing || report.cachedAt != nil`).
    - 2+ candidates: trailing controls keep **Locate…**, **Remove**; below the sentence (hidden while `action != nil`), render one `HStack` per candidate with `Text(verbatim: candidate).font(Typography.mono).textSelection(.enabled)` and a trailing **Reconnect** button (also disabled when `store.changing || report.cachedAt != nil`).
    - 0 candidates: unchanged (**Locate…** picker locally, typed path field on a peer).
    - Clicking **Reconnect** submits `.relocate(repository: report.value.repositoryId, path: candidate)` via `store.change(_:on:)`, which already rejects stale/cached reports and displays server refusals in `InlineCallout` on that row.
    - `RepositoryStage.untracked` unions `local.flatMap(\.foundAt)` into `known` so a moved local checkout is not also listed under **Add them**.
  - **Desktop **Portfolio → All records** & CLI `lf work ls --all`:** display `registration.sentence` verbatim; automatically show `Found at …` with no code changes.
  - **Mobile (`LoopflowiOS` / `LoopflowMobile`):** decodes `RepositoryRegistration` via the shared `swift/Loopflow/Models/Contract/MachineState.swift` mirror; `TaskFeedTests` fixture gains `"found_at": []`. (Adding a Mobile Reconnect button is a follow-up.)
  - **Chat vs work session launches:** unaffected; `machine.state` is a fleet reading, and Run-start `checkout_missing` refusals stay unchanged here (naming the found path in Run-start refusals is a follow-up).

## Boundaries & security

- **Latency & scale:** The scan runs on every `machine.state` recompute on real Machines (see **Skip** above). Measured shape on the live Mac: `~/src` holds 71 folders, 13 with a `.git` directory, 22 current registrations. Cost is 1 `observe::read_dir(root)` + 1 `observe::try_canonicalize` + 1 `observe::try_is_dir` + 1 bounded 128-byte `observe::file_bytes` per *unregistered* immediate child (already-registered children skip `.git` and locator reads). Zero Git subprocesses. All reads go through `observe`, so renaming/moving inside `repo_root` or writing a locator invalidates `machine.state` subscriptions automatically (any create or rename directly under `repo_root` now recomputes `machine.state`, which is the intended trigger); `portfolio::absolute` also switches its `canonicalize()` call to `observe::try_canonicalize` so a symlinked `repo_root` invalidates too.
- **Filesystem & macOS privacy boundary:** Scans only immediate children of `repo_root`. Never walks `~` or a missing path's arbitrary parent directory (avoids macOS TCC prompts on `~/Documents` / `~/Desktop`).
- **Untrusted input:** Locator reads are capped at 128 bytes via `observe::file_bytes` and strictly validated with `RepositoryId::parse`; no shell or Git subprocess is invoked on candidate directories during reads. Write authorization stays in `portfolio.set` `relocate` (authenticated local socket or peer link, re-verified under `lock_locator`).
- **Security review:** No auth, secrets, outbound data, or sandbox/credential changes; `lf security-review` is not required.

## What goes

Nothing is retired. Must survive: **Locate…** (local `NSOpenPanel` and peer `InputField`), **Remove**, `add` reconnecting by locator, and `reconcile_locked` refusals for live originals and foreign destinations.

Exclusions (follow-ups, not in this PR):
- Naming the candidate path and `lf repo --relocate` hint inside the Run-start `checkout_missing` refusal.
- Mobile UI **Reconnect** button.

Docs rewritten in place (done in `write-docs`):
- `docs/surfaces.md` (updated "Fix or remove a missing checkout" for one-click **Reconnect**, keeping **Locate…** for moves outside the portfolio folder; updated **Scan** / **Add them** so moved checkouts stay on their missing row)
- `docs/server.md` (bumped protocol revision 37 → 38, added `"found_at": []` to the `lf ready --json` example, and documented `found_at` and its `checkout_missing` example on `machine.state` registrations)
- `docs/troubleshooting.md` (added **Reconnect** alongside **Locate…**)
- `docs/config.md` (documented **Reconnect** and `repo_root` scanning under "Repository portfolio")
- `docs/view-ontology.md` (updated **Portfolio & set aside** and **Missing checkouts** rows for `found_at`, **Reconnect**, and `untracked` filtering)
- `rust/loopflow/src/server/README.md` (revision 37 → 38)
- `release/unreleased/moved-checkout-found-at.md` (revision 38 upgrade note)

## Visual Intent

- **Chrome budget.** No new chrome, no new window or pane headers. One additional quiet button (**Reconnect**) in an existing `RepositoryCheckout` row's trailing controls (at most three: **Reconnect**, **Locate…**, **Remove**), folding the peer path `InputField` out of the common case.
- **Hierarchy.** At a one-second squint the row is unchanged: Machine name (`MetaText`), then the sentence (`MetaText`). **Reconnect** leads the trailing controls as the likely action but stays `.quiet` (not `.accent`), since a missing checkout is routine recovery rather than an alarm. Multi-candidate rows (`Typography.mono` path + trailing **Reconnect**) appear only when 2+ copies of a Git directory match, and hide whenever **Locate…** or **Remove** is expanded.
- **Surfaces and themes.** Reuses `MetaText`, `LoopflowButtonStyle(.quiet)`, `Typography.mono`, and `InlineCallout` for failures on the existing `Setup` / footer stage. Zero new primitives, zero semantic color added, zero chips or leading bars; stays neutral across all 24 bundled themes.
- **Visual verification.** Add `OffscreenSnapshotHarnessTests` scenes for a missing peer checkout with 1 candidate (`repositories-reconnect`) and with 2 candidates (`repositories-candidates`), alongside existing `repositories-missing` and `repositories-locate`. Render with `uv run python scripts/loopflow-dev.py screenshots` and inspect every affected PNG in `Loopflow Dark`, `Loopflow Light`, and `Terracotta` before publishing.

## Passes

1. **Rust discovery, earlier-ID relocate fix, and contract field (highest risk first).**
   - Add required `pub found_at: Vec<String>` to `loopflow_model::contract::RepositoryRegistration` (`rust/loopflow-model/src/contract/machine_state.rs`).
   - Add `portfolio::discovery_root(home)` sharing `configured_root` with `portfolio::reading`, using `observe::try_canonicalize` in `absolute`.
   - Add `location::moved_checkouts` (observed reads only, 128-byte bounded locator read) and a `found_at` argument on `location::missing_sentence`.
   - Fix `location::reconcile_locked` so relocating a selected ID accepts a locator holding an earlier ID at the same `source` path and refuses replacement when a live original at `source` carries either `id` or an earlier ID at `source`.
   - Wire `moved_checkouts` into `ops/machine_state.rs::repository_registrations` (fast-path zero reads when no registration is `CheckoutMissing`).
   - Add focused Rust unit tests covering: rename under `repo_root` → 1 candidate + sentence → `portfolio::change_at(Relocate)` → `Current` & empty `found_at`; live original beside copy → no candidates & relocate refused; candidate with its own registration, linked worktree, hidden folder, garbage/oversized locator, symlink to registered repo → ignored cleanly; earlier-ID locator at same path → candidate on selected registration & relocate succeeds (and live original with earlier-ID locator still refuses copy); `cache.capture` dependencies invalidate on rename under `repo_root`; a store with several unrelated `checkout_missing` rows and unregistered folders spawns no Git subprocess and returns `found_at: []` for each.

2. **Protocol revision 38, fixtures, schema, and Swift contract mirror.**
   - Bump `REVISION`/`MIN_REVISION` to `38` in `rust/loopflow-execution/src/machine/wire.rs` and `swift/Loopflow/Services/ServerProtocol.swift`.
   - Mirror `public let foundAt: [String]` (required, no default) in `swift/Loopflow/Models/Contract/MachineState.swift`.
   - Update all DTO fixtures and test JSON builders:
     - `tests/fixtures/dto/contract_machine_state.json` (add `found_at` to all 5 rows; give the `checkout_missing` row a candidate `/src/new` and updated sentence)
     - `tests/fixtures/dto/contract_fleet_known.json`
     - `rust/loopflow-execution/tests/fixtures/dto/server/machine_stated.json`
     - `rust/loopflow-execution/tests/fixtures/dto/server/{hello,status,welcome}.json` (revision 38)
     - `swift/LoopflowTests/{RepositoriesTests,WorkPortfolioTests}.swift`, `swift/LoopflowiOSTests/TaskFeedTests.swift`
   - Regenerate `tests/fixtures/dto/server_schema.json` via `lf server describe --json`.
   - Verify Rust `contract::` + `server::schema` + `wire::` tests and Swift `ContractFixtureTests` + `ServerProtocolTests` (including absent-`found_at` rejection in both languages).

3. **Desktop one-click Reconnect, `untracked` filtering, view tests, and visual verification.**
   - Update `swift/LoopflowMac/Repositories/RepositoryCheckout.swift` for 1-candidate trailing **Reconnect** and 2+-candidate mono path lines, respecting disabled/cached state and hiding candidate lines when `action != nil`.
   - Update `swift/LoopflowMac/Repositories/RepositoriesStore.swift` (`RepositoryStage.untracked`) to exclude local `found_at`.
   - Add `RepositoriesTests` covering: 1-candidate local & peer **Reconnect** submits `.relocate`, 2-candidate rows each submit their own path, cached peer disables **Reconnect**, server refusal renders in `InlineCallout`, and `RepositoryStage.untracked` excludes local candidates.
   - Add `OffscreenSnapshotHarnessTests` scenes (`repositories-reconnect`, `repositories-candidates`), run `uv run python scripts/loopflow-dev.py screenshots`, and inspect the rendered PNGs in `Loopflow Dark`, `Loopflow Light`, and `Terracotta`.

4. **End-to-end headless check and final doc sync.**
   - Re-verify docs (`docs/surfaces.md`, `docs/server.md`, `docs/troubleshooting.md`, `docs/config.md`, `docs/view-ontology.md`, `rust/loopflow/src/server/README.md`, `release/unreleased/moved-checkout-found-at.md`) against final implementation details.
   - Run the headless `lf machine state --json` acceptance check in a temporary `LF_HOME` and verify affected Rust and Swift suites pass.

## Deferred findings

For `ship-review`. None blocks this work.

- **Two definitions of missing (separate outcome, small).** `ops/machine_state.rs::checkout_standing` reports `checkout_missing` only when the path does not exist; `location::require_checkout` refuses whenever the path is not a main checkout. If something recreates the old folder after a move (an editor or build tool), the row reads `Checkout at <old>.`, shows no `found_at`, and Runs still refuse. `portfolio.set` `remove` uses the path-exists rule too, so the standing and **Remove** must change together. Not observed on a real Machine; `checkout_missing_distinguishes_absent_moved_and_removed` constructs it.
- **Silent CLI, clicked server (held open).** `location::reconnect_current` reattaches on the same locator proof with no prompt when a Work command runs inside the moved folder. The server waits for **Reconnect** because a served read must not write and relocation repairs Git worktrees and may edit the portfolio list. A server-side reconciler would let `found_at` and **Reconnect** be deleted; it needs a writer that does not exist today.
- **Moves outside `repo_root` (note).** No real case: every missing path on the live fleet is under `~/src` or `~/.lf/demos`. The privacy-prompt reason for not scanning a missing path's parent is weaker than stated (`machine.state` already stats the registered path there on every read; Linux peers have no such prompts).
- **Two or more found paths (note).** Needs a copy plus a move. If the per-path rows prove fiddly in screenshots, fall back to **Locate…** with the paths selectable in the sentence; the wire list stays.
- **Planted locator (note).** An unpacked archive under `repo_root` carrying a locator for a missing registration is offered for **Reconnect**. Needs the Machine ID, repository ID, a missing row and a click; the full path is shown first, and **Locate…** accepts the same evidence today.
- **Earlier-ID relocate fix** was confirmed in this review by reading `reconcile_locked` (the `locator != id` refusal), not by running it. The live fleet has 14 `earlier_id` rows, so pass 1's test for it is load-bearing.
