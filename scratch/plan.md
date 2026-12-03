# LOO-1228: Telemetry drops codebase size; remove `lf repo tokens` and `lf wt timing`

Remove two measurement utilities (`lf repo tokens` and `lf wt timing`) and everything only they use. `lf repo tokens` is half of Desktop's **Go → Telemetry** window, so this change removes the window's two codebase cards; the PR title and body say "Telemetry drops its two codebase cards" in those words. `lf task retire` is already `hide = true` on main; nothing changes there and the PR does not claim it.

## Decisions (headless, marked for review)

Taken from `scratch/concept-review.html` recommendations; each is reversible from Git.

- **Remove both Telemetry codebase cards (review Q1a).** Codebase size is a property of the repository, not a record of agent work (`docs/telemetry.md` opening). Passed over: keeping `repo.tokens` as a Desktop-only read, which keeps `tokens.rs` (625 lines), `blob_tokens` and the DTOs for two cards.
- **Delete `lf wt timing` without a replacement (review Q2a).** The v0.13.9 one-second online p95 target for `lf wt list` can afterwards be checked only with `scripts/benchmarks/wt-list/profile.py`. Passed over: keep recording until the target is met — the instrument rarely gathered enough samples per build to trust a p95.
- **No cleanup code for `~/.lf/perf/`.** The PR body names `rm -r ~/.lf/perf` as the step left on each Machine (this laptop and the always-on one).
- **Rename the Telemetry repo filter from "codebase" to "repository".** After the cards go nothing in Telemetry measures a codebase.

## User-visible outcome

- `lf repo tokens` and `lf wt timing` no longer exist in CLI help or command dispatch; invoking either exits non-zero as an unknown subcommand.
- `lf server` no longer serves `repo.tokens`, and Loopflow Desktop's **Go → Telemetry** window drops its two codebase-size cards ("Codebase over time · 12 months" and "Codebase flame"), keeping ledger health, the local-repo filter picker, Session usage, and Retention.
- `lf wt list` no longer writes `~/.lf/perf/wt-list.jsonl` on every run.
- `lf task retire [issue]` stays hidden and working for `lf install`'s per-minute `com.loopflow.cleanup` job (`rust/loopflow/src/lf/commands/install/published.rs:814,827`); already true on main.

## Findings from codebase inspection

1. **Desktop UI consumer of `repo.tokens`:** `swift/LoopflowMac/Views/TelemetryDashboardView.swift` renders `CodebaseGrowthChart` and `CodeFlame` using `RegistryQueryLocal.shared.codebase(repoPath:)` and `codebaseHistory(repoPath:days:)`. Removing `ServedRead.repoTokens` requires removing those two cards, their supporting views/state, `import Charts`, and the `CodeNode` / `CodeSnapshot` / `CodeSlice` DTOs from `RegistryQuery.swift`. The repository picker (`[SessionHistory].localCodebases` / `shown(in:)`) still filters `DirectSessionUsageList`, so it and its test stay, renamed to repository terms (see Decisions).
2. **`lf task retire` is already hidden:** `TaskCommand::Retire` at `rust/loopflow/src/lf/mod.rs:2352` carries `#[command(hide = true)]` on main. No code change and no new test (concept review: a test that removed variants stay removed fails only when someone re-adds them on purpose; `documented_commands` already catches docs naming missing commands).
3. **`SCHEMA.md`, `docs/dev/reference.md`, and `revisions.rs` coupling:**
   - `scripts/schema_page.py` generates `rust/loopflow-storage/SCHEMA.md` from migrations and the ownership table in `docs/dev/reference.md`, and `scripts/check_architecture.py` validates that every live SQLite table is mapped and every link resolves. Removing the **Code-size measurement** row in `docs/dev/reference.md` must move `blob_tokens` (and the new migration filename) into the **Leaving the store** row before regenerating `SCHEMA.md`.
   - `rust/loopflow-storage/src/sqlite/revisions.rs` (`store_revisions_cover_every_table`) asserts both that every existing table is in `NEVER_DISPLAYED` or has triggers and that every `NEVER_DISPLAYED` entry still exists. Because `blob_tokens` stays in SQLite for the 30-day staging window, `"blob_tokens"` stays in `NEVER_DISPLAYED`, moved under a `// Leaving (LOO-1228)` comment.
   - `rust/loopflow-storage/src/migration_runner.rs:6984-7049` (`backup_snapshot_and_migration_share_one_exclusive_transaction`) writes to `blob_tokens` as a scratch probe table starting from `0.10.001_initial.sql`. Swap it to `waves (id, name, repo, created_at)`. `waves` is rebuilt by `wave_removal.sql`, `process_rows_on_owners.sql` and `0.12.13.001_release.sql`; each copies rows into the new table before `DROP TABLE waves`, so the probe row should survive — confirm when the test runs.
4. **Dead timing plumbing behind `lf wt timing`:**
   - `PROCESS_START` (`OnceLock<Instant>`) and `process_elapsed()` in `rust/loopflow-execution/src/journal/mod.rs:133,226,310` have no callers outside `wt_timing.rs` and can be deleted (`PROCESS_STARTED_AT` stays for `is_cli_process()` and process records).
   - `RemoteOutcome`, `impl From<&RemoteFailure> for RemoteOutcome`, `RemoteFacts.outcome`, and the `local_git` / `remote` / `remote_outcome` fields on `Listing` in `rust/loopflow-execution/src/git/worktrees.rs` have no callers outside `wt_timing.rs`. Both `wt_list` (`rust/loopflow/src/lf/commands/ops/mod.rs:1053`) and `prune_worktrees` (`git/worktrees.rs:1751`) still need `default_branch` alongside `worktrees`, so `Listing` slims down to `{ default_branch, worktrees }` and `list_worktrees_timed` becomes `worktree_listing` (with `list_worktrees` delegating to it).
   - `server::schema::either` in `rust/loopflow/src/server/schema.rs:351` is still used by `Read::SessionList` and stays.
   - Server protocol `REVISION` (11) and `MIN_REVISION` (10) stay unchanged; only `tests/fixtures/dto/server_schema.json` regenerates.

## Source of truth

- CLI command tree: `rust/loopflow/src/lf/mod.rs`
- Server wire schema: `rust/loopflow/src/lf/commands/read.rs` → `tests/fixtures/dto/server_schema.json` (mirrored by `swift/Loopflow/Services/RegistryQuery.swift` and verified by `ServerProtocolTests`)
- Store schema & leaving marks: `rust/loopflow-storage/src/migrations/` → `rust/loopflow-storage/SCHEMA.md` (via `scripts/schema_page.py` and `scripts/check_migrations.py`)

## Affected surfaces and consumers

- **Rust CLI (`loopflow`):** `RepoCommand`, `WtCommand`, `TaskCommand::Retire` (test-locked), `commands/read.rs`, `commands/ops/mod.rs`, `bin/lf.rs`.
- **Rust server schema & tests (`loopflow`):** `tests/fixtures/dto/server_schema.json`, `rust/loopflow/tests/served_reads.rs`, `rust/loopflow/tests/documented_commands.rs`.
- **Rust execution (`loopflow-execution`):** `ops/mod.rs`, `journal/mod.rs`, `git/worktrees.rs`.
- **Rust storage (`loopflow-storage`):** `sqlite.rs`, `sqlite/revisions.rs`, `migration_runner.rs`, new migration `rust/loopflow-storage/src/migrations/remove_blob_tokens.sql`, `SCHEMA.md`.
- **Swift (`Loopflow`, `LoopflowMac`, `LoopflowTests`):** `RegistryQuery.swift`, `TelemetryDashboardView.swift`, `ServerProtocolTests.swift`, `TelemetryCodebaseTests.swift` (renamed `TelemetryRepositoryFilterTests.swift`).
- **Docs:**
  - Updated in `write-docs`: `docs/telemetry.md`, `swift/README.md`, `scripts/benchmarks/wt-list/README.md`, `rust/loopflow/src/server/README.md`.
  - Remaining for Pass 1 (coupled to `remove_blob_tokens.sql` and `schema_page.py`): `docs/dev/reference.md`, `docs/dev/reference-code.md`, `rust/loopflow-storage/SCHEMA.md`.

## Absent and error states

- Running `lf repo tokens` or `lf wt timing` fails at Clap argument parsing with an unrecognized-subcommand error.
- Sending `{"kind": "repo.tokens", ...}` to `lf server` fails JSON deserialization as an unknown operation variant.
- Existing `blob_tokens` rows in `~/.lf/loopflow.db` stay untouched until a contract migration drops the table after the 30-day staging window (`due_removals.py`); `leaving_guard.rs` rejects any SQL touching `blob_tokens` in storage test stores.
- Existing `~/.lf/perf/wt-list.jsonl` files on Machines are left inert on disk and no longer appended to.

## Exclusions

- Historical release notes (`release/v0.13.2/NOTES.md`, `release/v0.13.9/NOTES.md`) and immutable historical SQL fixtures (`0.10.001_initial.sql`, `store_0_10_release.sql`, `store_0_12_8_task_pr.sql`) stay untouched.
- Dropping the `blob_tokens` SQLite table is deferred to a future contract migration after the 30-day staging window (`STAGING_DAYS` in `scripts/check_migrations.py`).
- `scripts/benchmarks/wt-list/profile.py` stays; only the `lf wt timing` section in its README is removed.

## Security and privacy

No auth, secret, credential, outbound telemetry, or deployment changes. Removing `~/.lf/perf/wt-list.jsonl` and `blob_tokens` writes only shrinks local state. `lf security-review` is not needed.

## What goes

- **Files deleted:**
  - `rust/loopflow/src/lf/commands/tokens.rs`
  - `rust/loopflow-execution/src/ops/wt_timing.rs`
- **Rust symbols removed:**
  - `RepoCommand::Tokens`, `WtCommand::Timing` (`rust/loopflow/src/lf/mod.rs`, `rust/loopflow/src/bin/lf.rs`)
  - `pub mod tokens` (`rust/loopflow/src/lf/commands/mod.rs`)
  - `Read::RepoTokens` and its match arms (`rust/loopflow/src/lf/commands/read.rs`, `rust/loopflow/tests/served_reads.rs`)
  - `SqliteStore::blob_tokens`, `SqliteStore::put_blob_tokens` (`rust/loopflow-storage/src/sqlite.rs`)
  - `pub mod wt_timing` (`rust/loopflow-execution/src/ops/mod.rs`)
  - `wt_timing()` and `wt_timing::{begin, listed}` hooks (`rust/loopflow/src/lf/commands/ops/mod.rs`)
  - `wt_timing::finish`, `PROCESS_START`, `process_elapsed()` (`rust/loopflow-execution/src/journal/mod.rs`)
  - `list_worktrees_timed` (replaced by `worktree_listing`), `Listing.{local_git, remote, remote_outcome}`, `RemoteOutcome`, `RemoteFacts.outcome` (`rust/loopflow-execution/src/git/worktrees.rs`)
- **Swift symbols removed:**
  - `ServedRead.repoTokens`, `codebase(repoPath:)`, `codebaseHistory(repoPath:days:)`, `CodeNode`, `CodeSnapshot`, `CodeSlice` (`swift/Loopflow/Services/RegistryQuery.swift`)
  - `CodebaseGrowthChart`, `CodeFlame`, `IcicleNode`, `compactTokens`, `breadcrumb`, `crumbs`, `crumb`, `focusedNode`, `find(_:in:)`, `codebaseTitle`, `repoSelection`, `loadCodebase()`, `codebaseDays`, `codebase`/`growth`/`focusPath`/`codebaseError` state, and `import Charts` (`swift/LoopflowMac/Views/TelemetryDashboardView.swift`)
- **Behavior and data preserved:**
  - `lf wt list [--json] [--sync]` and `lf wt prune` (using `worktree_listing` with `default_branch` + `worktrees`).
  - `lf task retire [issue]` execution and `lf install` cleanup schedule.
  - `TelemetryDashboardView` ledger health, repo picker (renamed `localCodebases` → `localRepositories`; `shown(in:)`), `DirectSessionUsageList`, and `RetentionCard`.
  - `blob_tokens` table DDL until its staged contract drop.

## Acceptance check and demo

Headless verification across CLI, schema, storage, and Swift:

```bash
# CLI surface
! cargo run -p loopflow --bin lf -- repo --help | grep -Eq '^ +tokens([[:space:]]|$)'
! cargo run -p loopflow --bin lf -- wt --help | grep -Eq '^ +timing([[:space:]]|$)'
! cargo run -p loopflow --bin lf -- repo tokens
! cargo run -p loopflow --bin lf -- wt timing
! cargo run -p loopflow --bin lf -- task --help | grep -Eq '^ +retire([[:space:]]|$)'
cargo run -p loopflow --bin lf -- task retire --help

# Migrations, schema page, architecture map
uv run python scripts/check_migrations.py
uv run python scripts/schema_page.py --check
uv run python scripts/check_architecture.py

# Focused Rust & Swift suites
cargo test -p loopflow-storage --lib leaving_guard::
cargo test -p loopflow-storage --lib sqlite::revisions::
cargo test -p loopflow-storage --lib migration_runner::tests::backup_snapshot_and_migration_share_one_exclusive_transaction
cargo test -p loopflow-execution --lib git::worktrees::
cargo test -p loopflow --lib server::schema::
cargo test -p loopflow --lib lf::tests::
cargo test -p loopflow --test integration documented_commands::
swift test --package-path swift --filter 'ServerProtocolTests|TelemetryRepositoryFilterTests'
```

## Passes

### Pass 1 — Built in `4c83f4a285`: Telemetry drops both codebase cards, the CLI and server token reads are gone, and `blob_tokens` is marked as leaving.

### Pass 2 — Built in `f52207659f`: `lf wt timing` and its recorder are gone, and listing and pruning use the same default-branch read.

All 74 focused Rust tests passed, covering CLI parsing, docs, worktree listing,
`--sync`, and pruning with fixture ownership. The Pass 1 binary appended to the
timing log fixture; the Pass 2 test verifies its bytes stay intact. A live CLI
check on a private Machine listed a `trunk` repository in text and JSON
without creating a timing directory, rejected both removed commands, omitted
`repo.tokens` from the server schema, and ran the hidden Task retirement command
after initializing the private registry.

Desktop visual review goes to QA. The full `lf wt prune` CLI fixtures go to
CI because they also read the installed Machine registry.

## Done when

- `lf repo tokens` and `lf wt timing` are absent from CLI help and rejected when invoked, with all dead Rust, Swift, schema, and doc code removed.
- Go → Telemetry shows ledger health, Session usage (with the Repo filter) and Retention, and nothing in Telemetry or its docs still says "codebase".
- `lf task retire [issue]` still parses and runs (unchanged from main).
- `blob_tokens` is marked `-- leaving: blob_tokens LOO-1228`, `SCHEMA.md` and `docs/dev/reference.md` match, and `check_migrations.py`, `schema_page.py --check`, `check_architecture.py`, `leaving_guard`, `server::schema`, `ServerProtocolTests`, and `TelemetryRepositoryFilterTests` pass.

## Review targets

Concept review at `a237e6070a` met targets 1, 2 and 5; target 3 only in letter; target 4 waits for the PR. The next concept review passes when:

1. Go → Telemetry with two or more local repositories opens on an "All repositories" picker entry; picking one narrows the Session usage card, and the header's Session and evidence-gap counts match what the card shows. `shown(in:)` loses its one-repository special case and the load only clears a selection whose repository vanished; `TelemetryRepositoryFilterTests` drops its "nothing to choose between" assertion.
2. `git grep -n 'perf/wt-list\|timing_samples'` returns nothing: `wt_list_leaves_existing_timing_samples_untouched` (`rust/loopflow/tests/worktree_tests.rs`) is gone, and the branch adds no test that only checks a removed command or recorder stays removed.
3. Targets 1, 2 and 5 from the last review still hold (removed-name grep, no Telemetry "codebase", probe test on `waves`).
4. At submit, the PR body leads with "Telemetry drops its two codebase cards", names `rm -r ~/.lf/perf` as the step left per Machine, and carries the last `lf wt timing` reading below. `lf scratch clear` deletes this plan at submit, so the body is written from it first.

## Pass 3 — next

Delivers targets 1 and 2: the Repo picker becomes a real filter with an off position (`swift/LoopflowMac/Views/TelemetryDashboardView.swift:12,16,30,58-69,87-90,165-167,179-193`, `swift/LoopflowTests/TelemetryRepositoryFilterTests.swift`), and the recorder test goes. Teaches whether the picker shape holds up in QA's Desktop pass. Checks: `swift test --package-path swift --filter TelemetryRepositoryFilterTests`; nothing Rust needs rebuilding for a test deletion.

**Decision marked for review (from review Q1a):** "All repositories" default chosen over removing the picker (Q1b — smaller, but the card shows only the first 30 Sessions, so quieter repositories would never appear) and over leaving it (Q1c — no worse than main, but this branch made the picker a pure filter and renamed it as one).

Done since the review: the Task is retitled "Telemetry drops codebase size; remove lf repo tokens and lf wt timing" (review finding 4); the branch name keeps the old wording.

**Build note:** `/Users/jack/src/loopflow/.git/shallow` exists (written 2026-12-03 13:02), so `loopflow-storage`'s `build.rs` gets an empty migration order and fails with `apply graph_process_task: no such column: is_local`. Set `LOOPFLOW_MIGRATION_ORDER` from `git log origin/main --first-parent` for storage builds until the repository is unshallowed.

## Last `lf wt timing` reading (for the PR body; not recoverable after deletion)

Read 2026-12-03 from `~/.lf/perf/wt-list.jsonl` on this laptop with installed `lf wt timing`: 235 samples in 63 version/repository/format buckets; median bucket holds one sample, four hold 20 or more. `~/src/etude`, lf 0.13.11, text: median 0.87s, p95 0.92s (3 samples). `~/src/loopflow`, lf 0.13.14, JSON: median 1.89s, p95 2.83s (3 samples; local git p95 2.63s, remote 2.18s). Best-sampled buckets (20–24 samples, older builds): median 1.08–1.42s, p95 1.47–3.99s. The v0.13.9 one-second online p95 target was unmet on the large repository at last reading.

## Deferred findings

- **Move checkout retirement into the server (separate outcome).** `com.loopflow.cleanup` starts `lf task retire` every minute beside an `lf server` that already runs hourly history pruning. A server timer would delete the job, its plist/cron line, `workspace-retirement.log` and the hidden command. Takes: a server timer, an install step removing the retired job, and updating `.lf/qa/` notes that call `lf task retire <task>`. Unchecked: whether cleanup must run while the server is down. Not filed; question 3 in `scratch/questions.md`.
- **Two spellings for machine-only commands.** Root uses a `__` prefix (enforced by `only_provider_side_commands_are_hidden_and_the_root_hides_no_flag`); nested ones (`task retire`, `desktop shell`, seven under `install`, `session restart`) use `hide = true`. Nobody trips on it today.
- **Later `blob_tokens` contract drop.** Deterministic counts keyed by Git blob SHA; the drop needs no export beyond what `check_migrations.py` asks for in form. Due after `STAGING_DAYS`; `due_removals.py` lists it.
