# LOO-1237: Isolate sandboxed installs, refuse store-behind promotions, and guard downgrades

## Root cause of the 2026-12-03 incident

Every link in the failure chain is confirmed in the repository and GitHub Releases:

1. **Why `install.sh` overwrote `/Applications/Loopflow.app` despite `--cli-only`, `HOME=$d/home`, `LF_INSTALL_DIR=$d/bin`, and `LF_HOME=$d/home/.lf`:**
   - `release/install.sh:268-272` defaults `applications_dir` to `/Applications` and checks `[ "$cli_only" != "1" ] || [ -n "$existing_app" ] || [ -e "$applications_dir/Loopflow.app" ]`. Because `/Applications/Loopflow.app` existed on the host Mac, `--cli-only` was ignored, `Loopflow.dmg` was downloaded, and `install.sh` passed `--app-target /Applications/Loopflow.app` to the downloaded `v0.16.0` binary.
   - `rust/loopflow/src/lf/commands/install.rs:2724-2725,2911-2935` (`installed_app` + `include_installed_app`) and `rust/loopflow/src/lf/commands/install/published.rs:167-178` (`app_destination`) have the same fallback to `/Applications/Loopflow.app` whenever it exists on disk.
   - `release/install.sh:68` reads/writes `STREAM_CONFIG="$HOME/.lf/config.yaml"`, ignoring `LF_HOME`.
2. **Why `install.sh` and `lf install promote` mutated the real `~/.lf`, `~/.lf-machine/install`, `~/.local/bin/lf`, and restarted the real Machine server:**
   - `rust/loopflow-execution/src/installation.rs:661-711` (`account_home()` via `libc::getpwuid_r(geteuid())`) ignores `$HOME`. `installation::root()`, `install.rs:lf_bin_dir()`, `store::production_database_path()`, and `promotion_lock::lock_path()` all resolve under `account_home()`, and `install.rs:isolate_candidate_command()` strips `LF_HOME`.
   - `install.rs:promote()` calls `installation::server::refresh_after_promotion()`, which resolves `installed_cli()` (`account_home()/.local/bin/lf`), strips all `LF_*` variables, and restarts the real Machine server.
   - Because `/Users/jack/.local/bin/lf` symlinked into `/Applications/Loopflow.app/Contents/MacOS/lf`, replacing `/Applications/Loopflow.app` immediately switched `~/.local/bin/lf` to `v0.16.0` as well.
   - Crucially, already-published release binaries (`v0.16.0`, `v0.15.x`) on GitHub cannot be retroactively patched: if `release/install.sh` invokes `"$src" install recover-switch` or `"$src" install promote` on a downloaded older binary in a disposable home, that older binary will still call `getpwuid_r` and reach into the real OS account.
3. **Why `preview` passed the store check and `stable` refused:**
   - On GitHub Releases, `stable` (`releases/latest`) is **`v0.15.1`** (`a101621e46`, 2026-10-30), while `preview` (newest non-prerelease) is **`v0.16.0`** (`3fbf3d2ca`, 2026-11-15).
   - `v0.15.1` predates PR `#1830` (`545fa6dc8a`, 2026-11-05, "Let older lf keep opening a newer store: delete the reader floor"). It checked `schema_migrations.reader_floor` on migrations past its head, saw `task_session_promotion` (from `#1807`), and refused with `"this store needs an lf that knows task_session_promotion"`.
   - `v0.16.0` shipped *after* `#1830`, which deleted the reader floor, merged `Behind` into `Compatibility::Current` (`install.rs:259`), and made `migration_runner.rs:validate_applied_schema` return `Ok(())` whenever `applied.len() > known.len()`. Against the Dec 3 store (~20 migrations ahead of `v0.16.0`), `v0.16.0` reported `Compatibility::Current { frontier: "work_memories" }` and `Verdict::Promote`, even though its own `preflight --json` emitted `candidate.latest_known_migration: "account_capacity_revision"` beside `compatibility.frontier: "work_memories"`.
4. **Why downgrades happened silently:**
   - Neither `release/install.sh`, `lf install`, nor `lf install promote` compares the candidate build against the currently installed build (neither by store frontier nor by version/commit). Even `published.rs:install_release()` downloads and executes the target release tag's own (unpatched) `install.sh` without pre-checking the candidate.

## User-visible outcome

- Running `release/install.sh` with a disposable `HOME` (`HOME != account_home`), a custom `LF_HOME` (`LF_HOME != $account_home/.lf`), or a custom `LF_INSTALL_DIR` targeting a directory outside an already-installed Machine writes only `<install_dir>/lf` (and `<LF_HOME or HOME/.lf>/config.yaml` when `--channel` is passed). `/Applications/Loopflow.app`, `~/.local/bin/lf`, `~/.lf`, `~/.lf-machine/install`, launchd/cron jobs, and the running Machine server are untouched — even when downloading unpatched older releases such as `v0.16.0`.
- Passing `--cli-only` or `LF_INSTALL_CLI_ONLY=1` to `release/install.sh` or `lf install` strictly skips `Loopflow.app` download and replacement even when `/Applications/Loopflow.app` exists on disk.
- Promoting a build whose migration catalog is behind the shared store (`applied` contains migrations unknown to the candidate) is refused on every channel (`stable`, `preview`, `dev`, `--version`, `lf install`, `lf install promote`, `lf install adopt`, and `release/install.sh`), including when the downloaded candidate is an already-shipped `v0.16.0` binary.
- Promoting a build older than the currently installed build (by store frontier, semver, release vs post-release dev build on the same semver, or embedded commit timestamp) is refused by default with a message naming both builds. Compatible-store downgrades (same store frontier) require `--allow-downgrade`; store-behind downgrades are never allowed.
- `lf install` only records `stream:` in `config.yaml` after the install check/promotion succeeds, so a refused stream switch leaves configuration unchanged.

## Acceptance check

1. **Isolated `install.sh` leaves `/Applications/Loopflow.app` and the real store untouched** (headless, offline via stubbed curl/tar using real `/usr/bin/id`, plus real compiled `lf` binary test for `lf install promote`):
   ```bash
   uv run pytest python/tests/test_shell_installer.py
   ```
   Expected: passes, including a test running `env -i PATH=... HOME=$tmp/home LF_INSTALL_DIR=$tmp/bin sh release/install.sh --channel preview --cli-only` (and without `--cli-only`, and with `LF_HOME=$tmp/home/.lf`) verifying `$tmp/bin/lf` is installed, `$tmp/home/.lf/config.yaml` has `stream: preview`, `Loopflow.dmg` is never requested, `install promote` / `install recover-switch` / `install schedule` are never invoked, and both `/Applications/Loopflow.app` and a fixture app directory are untouched.
2. **Real compiled `lf` binary in isolated home, store-frontier refusal, and downgrade guard:**
   ```bash
   cargo test -p loopflow --lib lf::commands::install::
   cargo test -p loopflow --test one_machine_tests
   ```
   Expected: passes, proving:
   - `HOME=$tmp/home LF_HOME=$tmp/home/.lf lf install promote --cli-target $tmp/bin/lf` writes only `$tmp/bin/lf`, refuses `--app-target /Applications/Loopflow.app`, and touches nothing under `account_home()`.
   - `build_preview` / `classify_compatibility` on a store migrated past `MIGRATIONS` returns `Compatibility::Incompatible` and `Verdict::Reject`.
   - `compare_builds` / `promote` refuses older semver, release replacing post-release dev (`0.16.0` replacing `0.16.0+<sha>`), and earlier `source_committed_at` unless `--allow-downgrade` is passed on a compatible store; refuses store-behind candidates even with `--allow-downgrade`.
   - `published::tests` verifies `lf install` rejects unpatched `v0.16.0` preflight JSON (`compatibility.kind == "current"`, `frontier != latest_known_migration`) before running any downloaded `install.sh` or downloading `Loopflow.dmg`.

## Source of truth

- **Disposable / isolated home definition:** One shared predicate (`installation::is_disposable_home()` in Rust; matching `account_home()` check in `release/install.sh`): true when canonicalized `$HOME` differs from OS account home (`getpwuid_r` in Rust; `id -un` + `~user` expansion in POSIX `sh`) OR `$LF_HOME` is non-empty and its canonicalized path differs from `<account_home>/.lf`.
- **Store compatibility for promotion:** `loopflow_storage::migration_runner::unknown_applied_tail(conn)` — returns applied migrations in `schema_migrations` beyond `MIGRATIONS`. Non-empty means the store is ahead of the candidate; `install.rs:classify_compatibility` emits `Compatibility::Incompatible { reason }` (preserving wire compatibility with existing `PromotionPreview` deserializers). For already-shipped candidates (`v0.16.0`) that still emit `Compatibility::Current`, both `release/install.sh` and `published.rs` also check `compatibility.kind == "current" && !frontier.is_empty() && candidate.latest_known_migration != frontier`.
- **Build ordering for downgrades:** `CandidateIdentity` emitted by `lf install preflight --json` — `latest_known_migration`, `package_version`, `build_version`, `build_label`, `source_revision`, and new optional `source_committed_at: Option<i64>` compiled into `rust/loopflow/build.rs` from `git show -s --format=%ct HEAD`.

## Affected surfaces and consumers

- `rust/loopflow-storage/src/migration_runner.rs` & `rust/loopflow-execution/src/store/migrations.rs`: expose `unknown_applied_tail(conn) -> StoreResult<Vec<String>>` (ordinary `open_sqlite` / `validate_sqlite_schema` stays unchanged so already-running older holders/Graphs still survive additive upgrades during the 30-day staging window).
- `rust/loopflow/build.rs`, `rust/loopflow-execution/src/build_identity.rs`, `rust/loopflow/src/build_info.rs`: embed `LOOPFLOW_BUILD_COMMITTED_AT` (Unix seconds from `git show -s --format=%ct HEAD`, empty when unavailable) and expose `source_committed_at() -> Option<i64>`.
- `rust/loopflow-execution/src/installation.rs`: expose `is_disposable_home() -> Result<bool>` and `disposable_lf_home() -> Result<PathBuf>` (canonicalized comparison against `account_home()` and `store::lf_home_dir()`).
- `rust/loopflow/src/lf/mod.rs` & `rust/loopflow/src/bin/lf.rs`: add `--allow-downgrade` to `SelfCommand::Install` and `InstallCommand::Promote`; wire through to `install::install` and `install::promote`.
- `rust/loopflow/src/lf/commands/install.rs`:
  - `CandidateIdentity`: add `source_committed_at: Option<i64>` (plain `Option<i64>` so older binaries' JSON without the field deserializes as `None`).
  - `classify_compatibility`: refuse with `Compatibility::Incompatible` whenever `unknown_applied_tail(conn)` is non-empty; avoid snapshotting the DB in `_read_executable_compatibility` when `compatibility` is not `AheadPending`.
  - `preflight`: inspect the disposable store (`disposable_lf_home().join("loopflow.db")`) when `is_disposable_home()` is true, instead of `production_database_path()`.
  - `promote` / `promote_from_installation`:
    - When `is_disposable_home()` is true: run an isolated directory-only install (refuse `--app-target` inside `/Applications` or `account_home()/Applications` and refuse `--cli-target` inside `account_home()` when `HOME != account_home`; atomically copy the candidate binary to `cli_target`; skip `promotion.lock`, `~/.lf-machine/install`, `~/.lf/bin`, `refresh_after_promotion()`, `install_link_receiver()`, and `run_sync_skills()`).
    - Delete `include_installed_app` (never silently inject `/Applications/Loopflow.app` when the caller omitted `--app-source`/`--app-target`).
    - Check downgrade against `prior` (active installation's `CandidateIdentity` via `read_binary_preflight` on the active CLI, falling back to `prior.selection.artifact_set` metadata) and refuse unless `allow_downgrade` is true and the store is compatible.
- `rust/loopflow/src/lf/commands/install/published.rs`:
  - `app_destination`: return `None` when `LF_INSTALL_CLI_ONLY=1` OR `is_disposable_home()` OR `cli` is in a custom `LF_INSTALL_DIR` outside the account install with no `LF_APPLICATIONS_DIR` and no `linked_app`.
  - `install`: when `is_disposable_home()`, use `disposable_lf_home()` for stream config, skip `recover_switch`, download/verify the release CLI tarball directly into `directory/lf` (never executing an old release's `install.sh`), and skip `schedule`.
  - `install` (real Machine): check downgrade & store compatibility *before* calling `run_verified_installer` (for `preview`/`stable`, pre-check tag semver/dev-on-release and inspect the downloaded tarball's `install preflight --json` including `latest_known_migration != frontier`) and *before* downloading `Loopflow.dmg` / calling `promote_build` (for `dev`). Record `stream:` in `config.yaml` only after installation succeeds. Pass `--allow-downgrade` through when the target binary/script supports it.
  - `schedule`: reuse `installation::is_disposable_home()`.
- `release/install.sh`:
  - Add `--allow-downgrade` option.
  - Fix `STREAM_CONFIG="${LF_HOME:-$HOME/.lf}/config.yaml"`.
  - Add `normalize_path`, `account_home` (POSIX `id -un` + validated `eval "acct=~$user"`), and `is_isolated_install`: true when `HOME != account_home`, OR `LF_HOME` is set and differs from `$acct/.lf`, OR `LF_INSTALL_DIR` is explicitly set outside `$acct/.local/bin` and `$acct/.lf/bin` while an account install already exists elsewhere and `$install_dir/lf` is not linked into it.
  - In isolated mode: skip `recover-switch`, skip `Loopflow.dmg`, skip `install promote`, skip `install schedule`; atomically copy verified `$src` to `$install_dir/lf` (`chmod +x`), record `stream:` in `$STREAM_CONFIG` if `--channel` was passed, and exit cleanly.
  - In real mode:
    - Run pre-promotion check on `$src` via `"$src" install preflight --json` (using pure POSIX `awk`):
      1. Refuse if `preflight` exits non-zero.
      2. Refuse if `compatibility.kind == "current"` and `frontier != ""` and `candidate.latest_known_migration != frontier` (catches unpatched `v0.16.0` on newer stores).
      3. If `$dst` exists and is executable, read `"$dst" install preflight --json` (best-effort) and refuse if `$src` is older than `$dst` (by semver, release vs `+` post-release dev, or `source_committed_at`) unless `--allow-downgrade` is passed.
    - Fix macOS app condition: only download and promote `Loopflow.dmg` when `[ "$(uname -s)" = "Darwin" ] && [ "$cli_only" != "1" ]` (never override `--cli-only` because `/Applications/Loopflow.app` exists).
    - Pass `--allow-downgrade` to `"$src" install promote` only when `"$src" install promote --help` advertises it.
- Tests & docs: `python/tests/test_shell_installer.py`, `rust/loopflow/tests/one_machine_tests.rs`, `release/README.md`, `docs/dev/machines.md`, `docs/dev/environment.md`.

## Absent and error states

- **Absent store (`loopflow.db` does not exist yet):** `read_store_evidence` returns `Compatibility::AheadPending` (`(uninitialized)`), so fresh installs and Docker smoke tests proceed normally.
- **Unreadable/corrupt store or `preflight` failure:** fails closed (`Verdict::Reject` / non-zero exit) before downloading `Loopflow.dmg` or modifying any target.
- **Uninstalled or broken `$dst` during `install.sh`:** if `$dst` does not exist or fails `preflight --json` (e.g., mid-switch interrupted install), the installed-vs-candidate downgrade comparison is skipped and store-frontier preflight still gates promotion.
- **Missing `id` or unmapped UID (minimal container without `/etc/passwd` entry):** `account_home` returns empty, so `HOME != acct` is false and a container with `HOME=/root` runs the normal install (preserving `scripts/publish_release.py`'s Ubuntu 24.04 Docker smoke test).
- **Missing `git` or tarball build without `.git`:** `LOOPFLOW_BUILD_COMMITTED_AT` is empty (`source_committed_at: None`); downgrade comparison still uses store frontier, semver, and release-vs-dev-on-release rules.
- **Unset `HOME` under `env -i`:** `release/install.sh` handles empty `HOME` safely under `set -u` (`${HOME:-}`) and requires `LF_INSTALL_DIR` if `HOME` is unset.

## Operational boundary

- **Already-shipped binaries (`v0.15.1`, `v0.16.0`):** `release/install.sh` and `published.rs` must enforce isolation, store-frontier refusal, and downgrade refusal *without* relying on any new flag or fix in the downloaded candidate binary.
- **Cross-version wire compatibility:** `PromotionPreview` JSON keeps its existing `Compatibility::Incompatible` tag and makes `CandidateIdentity.source_committed_at` an optional field so older binaries can still parse a newer candidate's preflight JSON and vice versa.
- **Portability:** `release/install.sh` uses only POSIX `/bin/sh` and standard BSD/GNU `awk` (no `jq`, `python3`, `bash`, or GNU-only `readlink -f`).
- **Scheduled updates (`launchd` / `cron`):** When a Machine is ahead of its recorded stream, scheduled `lf install` refuses cleanly without modifying binaries, app bundle, store, or server.

## Security and privacy

- **Touches install and release publishing (`release/install.sh`, `lf install`, `lf install promote`). Run `lf security-review` before delivery.**
- Every downloaded archive (`lf-<target>.tar.gz`, `Loopflow.dmg`, `install.sh`) continues to be verified against `SHA256SUMS` (and macOS app bundles via `codesign --verify --deep --strict` and `spctl --assess --type execute`) before any execution or file placement.
- In `release/install.sh`, `eval "acct=~$user"` only executes after strict allowlist validation of `$user` (`[A-Za-z0-9._-]`) so a malformed username can never inject shell code.
- Disposable-home installs in `lf install promote` explicitly reject `--app-target` paths under `/Applications` or `<account_home>/Applications` and `--cli-target` paths under `<account_home>` (when `HOME != account_home`), preventing an isolated process from escalating into the OS account's production installation.

## Exclusions

- Ordinary runtime store opening (`open_sqlite` / `validate_sqlite_schema` / `lf doctor`) continues to allow already-running older processes (holders, Graphs, terminal sessions) to read a newer additively-migrated store during the 30-day staging window.
- Sparkle appcast generation, R2 uploads, and GitHub Release publishing (`scripts/publish_release.py`) are unchanged (except verifying Docker smoke compatibility).
- `lf install rollback` stays fenced for receipt-managed installs as before.

## What goes

- `include_installed_app` and its test `partial_promotion_keeps_the_installed_bundle` in `rust/loopflow/src/lf/commands/install.rs` (replaced by explicit `--app-source`/`--app-target` handling so `promote` never silently pulls in `/Applications/Loopflow.app`).
- The old `#1830` promotion-downgrade test `an_older_candidate_selects_a_store_a_newer_build_migrated` in `rust/loopflow/src/lf/commands/install.rs` (replaced by tests asserting promotion refuses a store ahead of the candidate while ordinary `open_sqlite` keeps allowing additive tails).
- The old LOO-723 `--cli-only` override behavior and its tests (`test_cli_only_keeps_an_existing_app_in_the_update` in `python/tests/test_shell_installer.py`; `cli_only_skips_setup_but_keeps_an_existing_app` and `explicit_destination_wins_without_splitting_an_existing_cli_only_install` in `rust/loopflow/src/lf/commands/install/published.rs`), replaced by tests verifying `--cli-only` / `LF_INSTALL_CLI_ONLY=1` leaves `Loopflow.app` untouched while ordinary (`cli_only=0`) updates preserve custom app destinations.
- **Must survive:** Ordinary non-disposable macOS updates preserving custom `Loopflow.app` destinations via `linked_app` and `LF_APPLICATIONS_DIR`; `recover-switch` finishing interrupted switches before destination discovery; Docker release smoke testing (`scripts/publish_release.py`); live-holder additive store reads (`opening_frontier_tests.rs`, `doctor_tests.rs`).

## Choices made for review

- **`--cli-only` / `LF_INSTALL_CLI_ONLY=1` strictly skips `Loopflow.app`** rather than preserving LOO-723's rule that an existing `/Applications/Loopflow.app` overrides `--cli-only`. Passed over: refusing `--cli-only` when `/Applications/Loopflow.app` exists, which still blocked legitimate CLI-only testing on Macs with Desktop installed.
- **Disposable-home `install.sh` copies `$src` directly to `$install_dir/lf` without running `"$src" install promote` or `recover-switch`** rather than adding a flag to `lf install promote` and invoking `$src`. Passed over: delegating to `$src`, which cannot protect against already-shipped `v0.16.0` / `v0.15.x` binaries that hardcode `getpwuid_r`.
- **Store-behind refusal stays in promotion only** (`classify_compatibility`, `published.rs`, `install.sh`), keeping ordinary `open_sqlite` tolerant of additive migrations so live holders and Graphs keep working across upgrades. Passed over: restoring the old runtime `reader_floor`, which broke running holders during upgrades and required `reader-catalog.txt`.
- **Explicit `--allow-downgrade` for same-frontier downgrades only** (never bypassing store-frontier incompatibility), and `lf install` records `stream:` only after succeeding. Passed over: unconditionally forbidding all downgrades (blocks bisecting/reverting a bad commit with no schema change) or recording `stream:` before checking compatibility.

## Passes

### Pass 1: Store-frontier refusal & downgrade guard in Rust
- Add `unknown_applied_tail` in `rust/loopflow-storage/src/migration_runner.rs` and re-export in `rust/loopflow-execution/src/store/migrations.rs`.
- Embed `LOOPFLOW_BUILD_COMMITTED_AT` in `rust/loopflow/build.rs`, expose `source_committed_at()` in `build_identity.rs` / `build_info.rs`, and add `source_committed_at: Option<i64>` to `CandidateIdentity`.
- Update `classify_compatibility` in `rust/loopflow/src/lf/commands/install.rs` to return `Compatibility::Incompatible` when `unknown_applied_tail` is non-empty; avoid unnecessary DB snapshots when not `AheadPending`.
- Implement pure build comparison (`compare_builds` / `check_downgrade`) covering store frontier, semver, release-vs-dev-on-release, and `source_committed_at`. Wire `--allow-downgrade` through `lf/mod.rs`, `bin/lf.rs`, `install.rs`, and `published.rs`.
- Update `published.rs` (`install_release`, `main_build`) to pre-check candidates (including unpatched `v0.16.0` JSON where `compatibility.kind == "current"` and `frontier != latest_known_migration`) before running `run_verified_installer` or downloading `Loopflow.dmg`, and move `record_stream` after install succeeds.
- **Proves:** Store-behind promotions are refused on every channel (including simulated `v0.16.0`), same-frontier downgrades require `--allow-downgrade`, and ordinary `open_sqlite` tests (`opening_frontier_tests.rs`, `doctor.rs`) still pass.

### Pass 2: Disposable-home & `--cli-only` isolation in Rust
- Add `is_disposable_home()` and `disposable_lf_home()` in `rust/loopflow-execution/src/installation.rs`; reuse in `published.rs:schedule()`.
- Remove `include_installed_app` from `install.rs`. Update `install.rs:preflight` to read the disposable store when `is_disposable_home()`. Update `install.rs:promote` to perform an isolated directory-only install when `is_disposable_home()` (refusing `/Applications` and `account_home` targets, skipping `promotion.lock`, `~/.lf-machine/install`, server refresh, link receiver, and global skill sync).
- Update `published.rs:app_destination` so `LF_INSTALL_CLI_ONLY=1` and disposable homes return `None`, and update `published.rs:install` so disposable homes install directly into `directory/lf` without calling an older release's `install.sh` or touching `account_home()`.
- Add unit tests in `install.rs` and `published.rs` plus a real-binary integration test in `rust/loopflow/tests/one_machine_tests.rs`.
- **Proves:** Running the compiled `lf install promote` or `lf install preflight` with isolated `HOME` / `LF_HOME` installs only into the requested target and leaves `account_home()` and `/Applications/Loopflow.app` untouched.

### Pass 3: `release/install.sh` isolation, pre-promotion guards, tests, and docs
- Update `release/install.sh`:
  - Fix `STREAM_CONFIG="${LF_HOME:-$HOME/.lf}/config.yaml"` and safe `${HOME:-}`.
  - Add `--allow-downgrade`, `normalize_path`, `account_home`, and `is_isolated_install` (covering isolated `HOME`, custom `LF_HOME`, and custom `LF_INSTALL_DIR` when another account install exists).
  - Implement the isolated direct-install path (skipping `recover-switch`, `Loopflow.dmg`, `install promote`, and `install schedule`).
  - Implement the POSIX `awk` pre-promotion check in real mode (refusing failed preflight, store-ahead `v0.16.0`, and downgrades without `--allow-downgrade` before `recover-switch` or `Loopflow.dmg`).
  - Fix the macOS app condition so `--cli-only` strictly skips `Loopflow.dmg`.
- Update `python/tests/test_shell_installer.py`: keep non-disposable tests exercising full promotion (via stubbed `id`), replace obsolete `--cli-only` override tests, and add isolated-home tests using real `/usr/bin/id` verifying the real app target is untouched (matching both the 14:39 PT and 14:47 PT invocations), plus store-ahead `v0.16.0` and downgrade refusal tests.
- Update `release/README.md`, `docs/dev/machines.md`, and `docs/dev/environment.md` to document the isolation, store-frontier, and downgrade rules.
- **Proves:** The exact 14:39 PT and 14:47 PT commands install only into `$d/bin/lf` without touching `/Applications/Loopflow.app` or `~/.lf`, and a real-home `install.sh --channel preview` against a newer store refuses unpatched `v0.16.0`.

## Done when

- `env -i PATH=/usr/bin:/bin:/usr/sbin:/sbin HOME=$d/home LF_INSTALL_DIR=$d/bin sh release/install.sh --channel preview --cli-only` (and with `LF_HOME=$d/home/.lf`, and without `--cli-only`) installs only `$d/bin/lf` and writes stream config inside the isolated home, leaving `/Applications/Loopflow.app`, `~/.local/bin/lf`, `~/.lf`, `~/.lf-machine/install`, launchd/cron, and the running server untouched.
- `lf install promote` and `lf install preflight` with an isolated `HOME` or `LF_HOME` stay inside the disposable home and refuse `/Applications` or `account_home` targets.
- Promoting a build whose migrations are behind the shared store is refused on every channel (`stable`, `preview`, `dev`, `--version`), including when downloading unpatched `v0.16.0`.
- Promoting an older build onto a compatible store is refused unless `--allow-downgrade` is explicitly passed; store-behind downgrades are refused even with `--allow-downgrade`.
- Automated tests cover isolated `install.sh` (verifying real app target untouched), isolated real-binary `lf install promote`, store-behind refusal, and downgrade refusal, and `lf security-review` passes before delivery.
