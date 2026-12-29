# LOO-460 Plan: Report Loopflow Disk Footprint in `lf machine doctor`

## Outcome & demo

`lf machine doctor` (shortcut `lf doctor`, formerly `lf home doctor`) and its served read `machine.doctor` report Loopflow's allocated on-disk footprint across five buckets — store, WAL, migration backups, Session captures, and installed binaries — in both human output (a `footprint` check line) and `--json` (`footprint` object), and warn when total allocated size exceeds a stated `10.0 GiB` threshold (or when a scan truncates or hits unreadable paths). The line says what it counts: checkouts and build output under `workspaces/` (49 GiB of a 51 GiB Home on this Machine, against 1.4 GiB in the five buckets) are not in it, and the detail names `lf doctor --disk` for them. A warning names `lf doctor --prune`. The measurement uses only read-only filesystem metadata (`lstat` / `read_dir`) with a tight scan budget (`200_000` entries / `2 s`), never opens or copies SQLite, and never fails the command exit code.

**Demo (headless acceptance check):**

```bash
cargo test -p loopflow-execution --lib disk::footprint:: && \
cargo test -p loopflow --test integration doctor_tests:: && \
cargo run -p loopflow --bin lf -- machine doctor --json | jq '{footprint, check: (.checks[] | select(.name == "footprint"))}'
```

Against a populated `$LF_HOME`, the `footprint` object reports exact `st_blocks * 512` allocated bytes for `store_bytes`, `wal_bytes`, `migration_backups_bytes`, `captures_bytes`, `binaries_bytes`, `total_bytes`, `warning_threshold_bytes` (`10737418240`), `truncated`, and `unreadable_paths`; the `footprint` check prints the formatted breakdown and warns past `10.0 GiB`; `loopflow.db`, `history.db`, `$LF_HOME`, and `$TMPDIR` are byte-for-byte unchanged and uncopied; and `lf machine doctor` completes quickly on a real heavy Home (measured baseline on this Machine: ~0.0 ms for store/WAL, 0.3 ms for backups, 11 ms for binaries/artifacts, ~0.5–1.3 s for 36.7k capture entries vs 32 s for `lf machine doctor --disk`).

## Noun inventory

| Noun | Disposition | Reason / canonical replacement |
| --- | --- | --- |
| `lf home doctor` | `collapsed` | Renamed to `lf machine doctor` (shortcut `lf doctor`) in CLI v2 (#2162/#2176). Do not reintroduce a `home` subcommand. |
| `storage` (check and field name) | `collapsed` | Renamed `footprint`: `DoctorReport` already has a `store` field and a `store` check, and `jq .store` beside `jq .storage` reads as one thing. |
| `Footprint` (`footprint` on `DoctorReport`) | `survives` | New wire DTO in `loopflow_execution::disk` carrying the five allocated byte buckets, `total_bytes`, `warning_threshold_bytes`, `truncated`, and `unreadable_paths`. Lets callers read exact bytes from `lf doctor --json` without scraping check prose. |
| `footprint` check in `DoctorReport.checks` | `survives` | Distinct from `disk` (volume free space + external cleaner receipt) and `history` (retention window + oldest timestamps). Reports Loopflow's own allocated footprint and warns past the `10.0 GiB` limit or on partial/unreadable scans. |
| `FOOTPRINT_WARNING_BYTES` (`10 GiB`) | `survives` | Named constant in `loopflow_execution::disk`, matching `LOW_FREE_BYTES` and `PTY_HEADROOM`. No new config key (avoids inventing unrequested config surface). |
| A footprint tree walker | `deleted` | `disk/report.rs` `Scan::sizes` already walks with `symlink_metadata`, hardlink dedupe, `blocks * 512`, a budget and `truncated`. The footprint calls it with a tighter budget, so `captures_bytes` and the `runs` row of `--disk` come from one function. |
| `ScanBudget` | `collapsed` | Reuse existing `store::file_retention::ScanBudget` by adding `ScanBudget::with_limits(max_entries, max_duration)` instead of creating a second budget type. |
| `lf machine doctor --disk` (`MachineDiskReport`) | `survives` (unchanged) | Slow (~32 s) full-Home + Git-worktree + build-output prune preview; separate job from fast `lf machine doctor` health check. |
| Per-category warning thresholds | `deleted` | One total threshold (`10 GiB`) states the budget clearly; the single `footprint` line prints all five buckets so an oversized WAL, backup pile, or capture tree is immediately obvious. |

No SQLite migration pieces; zero tables or columns change.

## Source of truth & affected surfaces

**Canonical measurement (`rust/loopflow-execution/src/disk/footprint.rs`, re-exported from `disk`):**

Directory buckets are measured by the existing `Scan::sizes` in `disk/report.rs` (made `pub(super)`, with a `Scan` built from `ScanBudget::with_limits`); single files use one `symlink_metadata` each. No second walker. `unreadable_paths` is the count of `Scan.warnings`; a root that is absent (`NotFound`) is skipped before the walk so it never becomes a warning.

All five buckets measure allocated disk bytes via `symlink_metadata()` (`meta.blocks().saturating_mul(512)` on Unix), never following symlinks and deduplicating hardlinks `(meta.dev(), meta.ino())` when `meta.nlink() > 1` through one shared `HashSet<(u64, u64)>` across the whole measurement so a hardlink is never counted twice.

1. **`store_bytes`**: `database_path` (`$LF_HOME/loopflow.db`) and `loopflow_storage::history::history_path(database_path)` (`$LF_HOME/history.db`).
2. **`wal_bytes`**: `<database_path>-wal`, `<database_path>-shm`, `<history_path>-wal`, `<history_path>-shm`.
3. **`migration_backups_bytes`**: non-recursive scan of `database_path.parent()` for entries whose filename starts with `<db_file_name>.backup-` (covers fingerprinted backups from `migration_runner::migration_backups`, their `-wal`/`-shm` sidecars, interrupted `.tmp-*` snapshots, and older pre-fingerprint backups beside the store).
4. **`binaries_bytes`**:
   - `<lf_home>/bin` (content-addressed `lf-<sha256>`, legacy `lfd-*`, and private-home installs).
   - When `install_root` is `Some(root)` (production home only, i.e., `!custom_home_selected()`, resolving `installation::root()` = `<account_home>/.lf-machine/install`): `<root>/artifacts` (retained macOS `Loopflow.app` bundles; absent on Linux → 0 bytes) and `<root>/gates` (entry gate `gates/1/lf` on macOS and Linux).
   - When `custom_home_selected()` is `true` (tests and disposable `LF_HOME`s), `install_root` is `None` so OS-account `~/.lf-machine/install` (resolved via `getpwuid_r`) never leaks into isolated homes.
5. **`captures_bytes`** (scanned **last** so O(1) buckets are always exact even if `captures` truncates): `<lf_home>/runs` and `<lf_home>/machines/*/runs`.

**Consumers & wire surfaces:**

- `rust/loopflow/src/lf/commands/doctor.rs`:
  - `DoctorReport` adds `footprint: Footprint` (no `Default` derive, no `#[serde(default)]`).
  - `report_with` computes `footprint` and pushes `footprint.check()` (the sentence lives on `Footprint`) into `checks` right beside `disk`.
  - Human output (`print_checks`) automatically renders the `footprint` row using the existing `{mark}  {name:<13} {detail}` table.
  - Sizes print in MiB through the formatter `lf machine doctor --disk` uses (`commands/machine.rs` `size`, moved to `loopflow_execution::disk` and called from both), so `runs` shows the same digits in both reports. The limit prints as `10 GiB`.
  - Detail, ok: `<total> of a 10 GiB limit: store <n>, WAL <n>, migration backups <n>, Session captures <n>, binaries <n>. Checkouts and build output are not counted: lf doctor --disk.` Warn past the limit adds `lf doctor --prune removes expired captures and old backups.`
- `machine.doctor` RPC (`rust/loopflow/src/lf/commands/read.rs`): calls `doctor::report()`, so CLI and served reads return identical `DoctorReport` JSON.
- Server protocol revision (`rust/loopflow-execution/src/machine/wire.rs`, `swift/Loopflow/Services/ServerProtocol.swift`, `rust/loopflow-execution/tests/fixtures/dto/server/{hello,welcome,status}.json`, `tests/fixtures/dto/server_schema.json`): bump `REVISION` and `MIN_REVISION` `52 -> 53` because `DoctorReport` is part of `server_schema.json` (enforced by `scripts/check_repo_rules.py`); add `release/unreleased/doctor-footprint.md`. Swift does not decode `DoctorReport` (it only encodes `machine.doctor`), so only `ServerProtocol.swift` revision constants change in `swift/`.
- DTO wire fixture: pin `tests/fixtures/dto/doctor_footprint.json` and round-trip + missing-field test it in `rust/loopflow/tests/doctor_tests.rs`.
- Docs (edited):
  - `docs/telemetry.md` — `lf machine doctor` `footprint` check, `--json | jq .footprint` example, `10 GiB` threshold, read-only guarantee, and APFS clone caveat.
  - `docs/troubleshooting.md` — `footprint` in command overview, `Doctor reports a failure`, and `Disk filling up, stale worktrees, and branches` (example output, five bucket paths, exclusions, `10 GiB` / scan-budget / unreadable warnings, APFS caveat, and `--disk` / `--prune` handoff).

**Absent & error states:**

- Missing files or directories (`ErrorKind::NotFound`): contribute `0` bytes and are not errors (doctor still works cleanly on uninitialized homes without creating `loopflow.db`).
- Corrupt `loopflow.db`: measured by `lstat` without opening SQLite; reports actual allocated bytes and leaves file contents untouched.
- Non-`NotFound` I/O errors (e.g., permission denied on a subdirectory): increment `unreadable_paths`, keep scanning remaining paths, and force `Status::Warn` on the `footprint` check so incomplete reads never appear `ok`.
- Scan budget exhaustion (`200_000` entries or `2 s`): sets `truncated = true`, stops descending, preserves exact counts for already-measured buckets (`store`, `wal`, `migration_backups`, `binaries`), and forces `Status::Warn` noting a partial scan.
- `footprint` check emits `Status::Ok` or `Status::Warn`, never `Status::Fail` (same policy as `disk`, `history`, `ptys`).

## Boundaries & security

- **Latency & scale limits:** Dedicated `ScanBudget::with_limits(200_000, Duration::from_secs(2))` bounds worst-case wall time under `2 s` even if `$LF_HOME/runs` grows to millions of files. O(1) buckets (`store`, `wal`, `migration_backups`, `binaries`) run before `captures`, so they finish in `< 20 ms` regardless of capture count.
- **Read-only guarantee:** Only `fs::symlink_metadata` and `fs::read_dir` are called. Never opens SQLite, never writes `-wal`/`-shm`, never creates or copies files in `$LF_HOME` or `$TMPDIR`.
- **Platform parity:** Uses Unix `MetadataExt::blocks() * 512` (512-byte POSIX blocks on both macOS and Linux, matching `disk/report.rs`, `file_retention.rs`, and `build_cleanup.rs`). On APFS, cloned files report their full allocated blocks (same caveat as `du` and `--disk`). On Linux, absent `<install_root>/artifacts` reads as `0` bytes while `<lf_home>/bin` and `<install_root>/gates` are counted normally.
- **Security and privacy:** No auth, secrets, outbound network data, credential forwarding, or untrusted content parsing. Symlinks are never followed (prevents directory-escape or cycle loops); file contents are never read; filenames inside captures/backups are not emitted in check output. `lf security-review` is not needed.

## What goes

- **Deleted:** None. Existing `disk` (volume free space + cleaner), `history` (retention window), and `--disk`/`--prune` commands remain intact.
- **Exclusions (explicitly out of scope for LOO-460):**
  - Narrowing `session_driver_exit` index, prompt deduplication, Codex account-home retention, and legacy directory archival (listed in the brief as unfiled follow-ups).
  - Adding a configurable threshold setting in `config.yaml` or changing Desktop/Mobile UI views.
  - Modifying `lf machine doctor --disk` or `MachineState.disk`.

## Passes

1. **Built 1381c6fa3** — Footprint, doctor, DTO fixture and docs. Two unit and 13 doctor tests passed across runs. Live Home reported 1,414.0 MiB complete. The budget covers all directory enumeration. Check served parity in rust/loopflow/tests/served_reads.rs where WAL allocation can change between calls.

2. **Built ce10e5720** — Revision 53, handshake fixtures, schema and release note. All 72 focused Rust tests passed including full doctor parity. Repository rules and architecture passed. Swift ServerProtocolTests deferred to CI because local Swift 6.1 cannot load the 6.2 manifest.

3. **Built review at ce10e5720** — No review targets raised. Live Home printed 1414.1 MiB, ok, exit 0. Served parity passed four more runs. `--prune` does remove expired captures and old backups, as the warning says.

## Deferred findings

For `ship-review`. None blocks the build.

- **The five buckets are a small part of Home.** Measured here on 2026-12-28: five buckets 1.4 GiB, `workspaces/` 49.4 GiB, and outside both `scratch` 187 MiB, `logs` 109 MiB, `accounts` 99 MiB, `context-deliveries` 20 MiB, `screens` 18 MiB, `review` 12 MiB. The acceptance names the five and a full `workspaces/` walk is what makes `--disk` slow, so the line states the exclusion instead of counting it. Challenge to the constraint: a sixth "everything else in Home except `workspaces/`" bucket is one more bounded walk (about 0.5 GiB, few entries) and would make the total mean "Home minus checkouts". Separate outcome, small.
- **The 10 GiB limit is seven times today's heavy-use footprint.** It catches a runaway, and says nothing while captures double. It is one constant; a retention budget (the LOO-390 follow-ups) is the thing that would set it properly.
- **`install_root` is skipped under a custom `LF_HOME`.** `check_installation` in the same report already reads the account's install root in a custom home, so the footprint's guard is a second policy in one report. Kept because it lets the integration test assert exact totals. Alternative: always count it and assert exact bytes per Home bucket only.
- **Three size units in disk reporting.** The `disk` line prints decimal GB (`50 GB` limit), `--disk` prints MiB, build cleanup docs say GiB. This plan follows `--disk`. One unit across all three is a separate small cleanup.
- **`machine.doctor` pays the capture walk on every call.** Measured 0.2 s warm for 36.7k entries; doctor itself takes about 1.0 s. Nothing subscribes to `machine.doctor` and Swift does not decode it, so no cache through `observe::derived` is planned. Revisit if Desktop starts reading it.
- **Served parity compares `wal_bytes` across two reads.** `server_operations_match_their_lf_commands` in `rust/loopflow/tests/served_reads.rs` blanks `ptys` and `disk` because they move between the CLI and served read; the footprint is compared whole. Passed 5 of 5 runs because nothing writes the store between the reads. If it fails on `wal_bytes`, blank that figure the way `disk` is blanked; do not retry.
- **A missing install root is counted in `unreadable_paths`.** `observe::footprint` adds one when `installation::root()` fails, so the line warns. The warning is right; the count then includes something that is not a scanned path.
