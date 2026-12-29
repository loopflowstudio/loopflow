# LOO-460 Plan: Report Loopflow Disk Footprint in `lf machine doctor`

## Outcome & demo

`lf machine doctor` (shortcut `lf doctor`, formerly `lf home doctor`) and its served read `machine.doctor` report Loopflow's allocated on-disk footprint across five buckets — store, WAL, migration backups, Session captures, and installed binaries — in both human output (a `storage` check line) and `--json` (`storage` object), and warn when total allocated size exceeds a stated `10.0 GiB` threshold (or when a scan truncates or hits unreadable paths). The measurement uses only read-only filesystem metadata (`lstat` / `read_dir`) with a tight scan budget (`200_000` entries / `2 s`), never opens or copies SQLite, and never fails the command exit code.

**Demo (headless acceptance check):**

```bash
cargo test -p loopflow-execution --lib disk::storage:: && \
cargo test -p loopflow --test integration doctor_tests:: && \
cargo run -p loopflow --bin lf -- machine doctor --json | jq '{storage, check: (.checks[] | select(.name == "storage"))}'
```

Against a populated `$LF_HOME`, the `storage` object reports exact `st_blocks * 512` allocated bytes for `store_bytes`, `wal_bytes`, `migration_backups_bytes`, `captures_bytes`, `binaries_bytes`, `total_bytes`, `warning_threshold_bytes` (`10737418240`), `truncated`, and `unreadable_paths`; the `storage` check prints the formatted breakdown and warns past `10.0 GiB`; `loopflow.db`, `history.db`, `$LF_HOME`, and `$TMPDIR` are byte-for-byte unchanged and uncopied; and `lf machine doctor` completes quickly on a real heavy Home (measured baseline on this Machine: ~0.0 ms for store/WAL, 0.3 ms for backups, 11 ms for binaries/artifacts, ~0.5–1.3 s for 36.7k capture entries vs 32 s for `lf machine doctor --disk`).

## Noun inventory

| Noun | Disposition | Reason / canonical replacement |
| --- | --- | --- |
| `lf home doctor` | `collapsed` | Renamed to `lf machine doctor` (shortcut `lf doctor`) in CLI v2 (#2162/#2176). Do not reintroduce a `home` subcommand. |
| `StorageFootprint` (`storage` on `DoctorReport`) | `survives` | New wire DTO in `loopflow_execution::disk` carrying the five allocated byte buckets, `total_bytes`, `warning_threshold_bytes`, `truncated`, and `unreadable_paths`. Lets callers read exact bytes from `lf doctor --json` without scraping check prose. |
| `storage` check in `DoctorReport.checks` | `survives` | Distinct from `disk` (volume free space + external cleaner receipt) and `history` (retention window + oldest timestamps). Reports Loopflow's own allocated footprint and warns past the `10.0 GiB` limit or on partial/unreadable scans. |
| `STORAGE_WARNING_THRESHOLD_BYTES` (`10 GiB`) | `survives` | Named constant in `loopflow_execution::disk`, matching `LOW_FREE_BYTES` and `PTY_HEADROOM`. No new config key (avoids inventing unrequested config surface). |
| `ScanBudget` | `collapsed` | Reuse existing `store::file_retention::ScanBudget` by adding `ScanBudget::with_limits(max_entries, max_duration)` instead of creating a second budget type. |
| `lf machine doctor --disk` (`MachineDiskReport`) | `survives` (unchanged) | Slow (~32 s) full-Home + Git-worktree + build-output prune preview; separate job from fast `lf machine doctor` health check. |
| Per-category warning thresholds | `deleted` | One total threshold (`10 GiB`) states the budget clearly; the single `storage` line prints all five buckets so an oversized WAL, backup pile, or capture tree is immediately obvious. |

No SQLite migration pieces; zero tables or columns change.

## Source of truth & affected surfaces

**Canonical measurement (`rust/loopflow-execution/src/disk/storage.rs`, re-exported from `disk`):**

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
  - `DoctorReport` adds `storage: StorageFootprint` (no `Default` derive, no `#[serde(default)]`).
  - `report_with` computes `storage` and pushes `loopflow_execution::disk::storage_check(&storage)` into `checks` right beside `disk`.
  - Human output (`print_checks`) automatically renders the `storage` row using the existing `{mark}  {name:<13} {detail}` table.
- `machine.doctor` RPC (`rust/loopflow/src/lf/commands/read.rs`): calls `doctor::report()`, so CLI and served reads return identical `DoctorReport` JSON.
- Server protocol revision (`rust/loopflow-execution/src/machine/wire.rs`, `swift/Loopflow/Services/ServerProtocol.swift`, `rust/loopflow-execution/tests/fixtures/dto/server/{hello,welcome,status}.json`, `tests/fixtures/dto/server_schema.json`): bump `REVISION` and `MIN_REVISION` `52 -> 53` because `DoctorReport` is part of `server_schema.json` (enforced by `scripts/check_repo_rules.py`); add `release/unreleased/doctor-storage.md`. Swift does not decode `DoctorReport` (it only encodes `machine.doctor`), so only `ServerProtocol.swift` revision constants change in `swift/`.
- DTO wire fixture: pin `tests/fixtures/dto/doctor_storage.json` and round-trip + missing-field test it in `rust/loopflow/tests/doctor_tests.rs`.
- Docs: update `docs/telemetry.md` and `docs/troubleshooting.md` to document the `storage` check, the `10.0 GiB` threshold, APFS clone caveat, and how it relates to `lf machine doctor --disk` / `--prune`.

**Absent & error states:**

- Missing files or directories (`ErrorKind::NotFound`): contribute `0` bytes and are not errors (doctor still works cleanly on uninitialized homes without creating `loopflow.db`).
- Corrupt `loopflow.db`: measured by `lstat` without opening SQLite; reports actual allocated bytes and leaves file contents untouched.
- Non-`NotFound` I/O errors (e.g., permission denied on a subdirectory): increment `unreadable_paths`, keep scanning remaining paths, and force `Status::Warn` on the `storage` check so incomplete reads never appear `ok`.
- Scan budget exhaustion (`200_000` entries or `2 s`): sets `truncated = true`, stops descending, preserves exact counts for already-measured buckets (`store`, `wal`, `migration_backups`, `binaries`), and forces `Status::Warn` noting a partial scan.
- `storage` check emits `Status::Ok` or `Status::Warn`, never `Status::Fail` (same policy as `disk`, `history`, `ptys`).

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

1. **Pass 1 — Storage measurement & `storage` check (`loopflow-execution` + `doctor`):**
   - Add `ScanBudget::with_limits` in `rust/loopflow-execution/src/store/file_retention.rs`.
   - Create `rust/loopflow-execution/src/disk/storage.rs` (re-exported from `disk.rs`) with `STORAGE_WARNING_THRESHOLD_BYTES` (`10 GiB`), `StorageFootprint`, `measure_storage`, `measure_storage_with_budget`, and `storage_check`.
   - Wire `storage` field and `storage` check into `DoctorReport` in `rust/loopflow/src/lf/commands/doctor.rs` (passing `install_root` only when `!custom_home_selected()`).
   - Unit tests in `disk/storage.rs`: all five buckets, sparse files (`allocated < logical`), hardlink deduplication, symlink loop safety, threshold warning vs ok, truncation warning with small budget, unreadable directory warning, absent/missing home creating nothing, and `install_root` inclusion vs omission.
   - Integration tests in `rust/loopflow/tests/doctor_tests.rs`: end-to-end `lf machine doctor --json` and human output on populated Home verifying exact allocated bytes, read-only / no-copy guarantee (`loopflow.db`, `history.db`, `$LF_HOME`, `$TMPDIR` unchanged), and `tests/fixtures/dto/doctor_storage.json` round-trip + missing-field rejection.

2. **Pass 2 — Protocol revision, fixtures, served-read parity & docs:**
   - Bump `REVISION` and `MIN_REVISION` (`52 -> 53`) in `rust/loopflow-execution/src/machine/wire.rs`, `swift/Loopflow/Services/ServerProtocol.swift`, and `rust/loopflow-execution/tests/fixtures/dto/server/{hello,welcome,status}.json`.
   - Regenerate `tests/fixtures/dto/server_schema.json` with `cargo run -p loopflow --bin lf -- server describe --json > tests/fixtures/dto/server_schema.json`.
   - Add `release/unreleased/doctor-storage.md` and update `docs/telemetry.md` and `docs/troubleshooting.md`.
   - Verify `server::schema::`, `dto_fixtures::`, `served_reads::`, `swift test --disable-sandbox --package-path swift --filter ServerProtocolTests`, and `uv run python scripts/check_repo_rules.py` (plus `scripts/check_architecture.py`).
