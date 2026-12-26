# Skip downloading dev-stream artifacts when target main SHA is already installed

## Outcome & demo

When `lf install` runs on the `dev` stream (including the 5-minute `com.loopflow.refresh` LaunchAgent / cron schedule) or with `lf install --revision <sha>` on the main Machine, it compares the resolved `Packages (main)` workflow run's `headSha` against the installed build before downloading `lf-<target>` or `Loopflow-dmg`. When the target revision is already installed and settled, `lf install` downloads zero artifacts, skips redundant promotion/hashing/scheduling, prints `main: <sha> is already installed.`, and finishes in ~1 second (dominated solely by the single `gh run list` call, measured at ~0.84s).

**Headless acceptance check:**
```bash
env $(env | grep '^LF_' | cut -d= -f1 | sed 's/^/-u /') \
  cargo test -p loopflow --lib lf::commands::install::published::tests < /dev/null
```
Specifically, new unit tests in `rust/loopflow/src/lf/commands/install/published.rs` prove with a stub `gh` that fails on `run download` that:
1. A settled main-Machine install (CLI-only and macOS `Loopflow.app`) matching `headSha` returns `Ok(false)` without invoking `gh run download` or `promote_build`.
2. Matching files on disk with unsettled installation metadata (missing `active.json`, missing settled receipt, missing entry gate, or lingering `Concerto.app`) skip `gh run download` and reconcile in-place through `promote_build`.
3. Any mismatch — older SHA, dirty build (`<sha>-dirty`), missing/stale/detached `Loopflow.app`, `LoopflowSourceRevision` mismatch in `Info.plist`, or pending/incompatible store migrations — falls through to download and promote.
4. Private-Home installs (`LF_HOME` / alternate `HOME`) keep their existing direct-download behavior (`one_machine_tests::private_stream_install_copies_the_cli_and_records_only_a_successful_install` and `pinned_revision_installs_only_the_requested_build_without_switching_streams` stay green).

## Probes & measurements

Verified against this Machine before planning:
- `gh run list --repo loopflowstudio/loopflow --workflow main-packages.yml --branch main --status success --limit 1 --json databaseId,headSha`: **0.84s** wall-clock; returns 40-char `headSha`.
- `scripts/release-loopflow.py` + `scripts/bundle_version.py` stamp `LoopflowSourceRevision` with the full 40-char git SHA into `Loopflow.app/Contents/Info.plist` on every `Packages (main)` build (verified on live `/Applications/Loopflow.app/Contents/Info.plist`; `plutil -convert json -o -` takes **4ms**). Dirty builds stamp `<sha>-dirty` in both `Info.plist` and `build_info::source_revision()`, so exact equality rejects them.
- `lf install preflight --json` takes **0.67–1.18s** because `migrations::validate_sqlite` replays all migrations in memory and runs `PRAGMA foreign_key_check` across the full database, and `_read_executable_compatibility` compiles every active Wave graph on disk.
- Calling `promote_build` on an already-settled install runs `lf install preflight --json` twice more and SHA-256 hashes the 128 MB `Loopflow.app` tree multiple times plus `lsregister -f` (~4–5s total).
- Reading the `schema_migrations` ledger via `migrations::pending_install_migrations` on a read-only SQLite connection plus reading `~/.lf-machine/install/active.json`, `receipts/`, and `gates/1/lf` takes **<10ms** total.

## Noun inventory

| Noun | Disposition | Role / reason |
|---|---|---|
| `Stream` / `Selection` (`published.rs`) | survives | Existing stream/pin dispatch; unchanged. |
| `main_run` `(database_id, head_sha)` (`published.rs`) | survives | Canonical target lookup from `gh run list` on `main-packages.yml`. |
| `main_build` (`published.rs`) | survives (reshaped) | Changes return type `Result<()>` → `Result<bool>` (matching `install_release`) and checks settled/current state before downloading any artifact on main-Machine installs. |
| `InstalledTarget` (`Release(&str)`, `Revision(&str)`) | survives (new private enum in `published.rs`) | Unifies release-tag and main-SHA identity checks across `is_current` and `has_installed_app` without duplicating symlink/executable/bundle checks. |
| `has_release_app` (`published.rs`) | collapsed → `has_installed_app` | Generalized to verify `CFBundleShortVersionString` for `Release` or `LoopflowSourceRevision` for `Revision`, plus executable `Loopflow`/`lf` and canonical symlink pairing. |
| `is_current` (`published.rs`) | survives (reshaped) | Takes `InstalledTarget` instead of raw release `&str`; for `Revision`, checks `preflight.candidate.source_revision == revision && preflight.is_exact()`. |
| `is_settled_main_install` / `is_settled_main_install_at` (`published.rs`) | survives (new private helper) | Fast (<10ms) verification that `active.json`, settled receipt, entry gate, public `lf` symlink, `Loopflow.app` (if expected), absence of `Concerto.app`, CLI revision, and `schema_migrations` frontier all already match `headSha`, avoiding ~4–5s of redundant preflight + 128 MB tree hashing on 5-minute ticks. |
| `active_selection_has_settled_receipt`, `verify_cli_target` (`install.rs`) | survives (reused via `super::`) | Existing promotion invariants reused directly by `published.rs` rather than duplicated. |
| `InstallationState::Settled` / `ActiveInstall` (`loopflow-execution`) | survives | Existing canonical installation authority in `~/.lf-machine/install/active.json`. |

No SQLite tables, columns, migrations, wire DTOs, CLI flags, or config keys are added or changed.

## Source of truth & affected surfaces

- **Target revision source of truth:** `gh run list --repo loopflowstudio/loopflow --workflow main-packages.yml --branch main --status success --limit 1 --json databaseId,headSha` (with `--commit <sha>` for `--revision`).
- **Installed build & authority source of truth:**
  - CLI binary at `directory.join("lf")` (canonicalized): when the invoking executable IS the canonical installed CLI (always true for scheduled refreshes and normal `lf install`), `crate::build_info::source_revision()` gives the compiled-in 40-char SHA in 0ms; otherwise `inspect(&lf, &["install", "preflight", "--json"])` supplies `candidate.source_revision`.
  - macOS app bundle at `app_destination(&cli)` when `Some`: `Contents/Info.plist` key `LoopflowSourceRevision` + executable `Contents/MacOS/Loopflow` and `Contents/MacOS/lf` + canonical symlink pairing with `directory.join("lf")`.
  - Installation settlement at `installation::root()` (`~/.lf-machine/install`): `active.json` (`InstallationState::Settled` with `InstallSource::Published`, `store == production_database_path()`, `artifact_set.source_revision == revision`, matching `ArtifactRole::App` presence), settled receipt in `receipts/`, `gates/1/lf`, verified public symlink (`verify_cli_target`), and absence of legacy `Concerto.app`.
  - Store migration frontier at `store::production_database_path()`: `migrations::pending_install_migrations` returns `Ok([])` on a read-only connection (proving zero pending and zero unknown applied migrations).
- **Absent / error states:** Every absent file, unreadable plist/receipt/store, non-`Settled` installation state, dirty `-dirty` suffix, detached CLI symlink, or non-empty/errored migration check returns `false` (fail-closed) and falls through to either in-place `promote_build` (if files + full `preflight.is_exact()` match) or full artifact download + verification + promotion. `recover_switch(None)?` continues to run first before any stream check.
- **Sibling install paths traced:**
  - **`dev` stream (macOS with `Loopflow.app`, macOS CLI-only, Linux) & `--revision <sha>` on main Machine:** go through `main_build` → gain pre-download settled fast-path + in-place reconcile fallback.
  - **Private Homes (`LF_HOME=...` / alternate `HOME`):** `private == true` skips main-Machine settled/current checks and installs the standalone CLI directly, matching `install_release_tag` (no `Loopflow.app`, no `active.json`, no schedule).
  - **`preview` / `stable` / `--version <tag>` (`install_release_tag`):** already check `is_current` before downloading; share the unified `InstalledTarget` / `has_installed_app` helpers with unchanged behavior.
  - **Remote SSH hosts (`lf machine update`, `machine.rs` + `remote.rs`):** already skip `matching_package` / upload when `remote.version == local && pin.is_some()`.
  - **`release/install.sh`:** handles only `stable`/`preview` bootstrap, not `dev`.
- **Docs:** Update the single freshness sentence in `release/README.md` to mention source revision alongside release version.

## Boundaries & security

- **Latency & bandwidth:** No-op scheduled `dev` check makes 1 `gh run list` call (~0.84s), 0 `gh run download` calls (0 bytes downloaded vs ~150+ MB today), 0 `hdiutil`/`codesign`/`spctl` calls, 0 128 MB tree hashes, and 0 `launchctl`/`crontab` refreshes (total ~0.85–1.0s).
- **Recovery:** `super::recover_switch(None)?` runs before `main_build`, so an interrupted switch is always recovered before checking currentness. Unsettled metadata with matching binaries reconciles in-place via `promote_build` without re-downloading.
- **Security and privacy (install & release publishing):**
  - No trust downgrade on new builds or repairs: whenever any freshness or settlement check fails, `main_build` downloads from GitHub Actions, validates `preflight.candidate.source_revision` and `preflight.require_promotable()` on the downloaded CLI, verifies the DMG with `hdiutil verify`, `codesign --verify --deep --strict`, and `spctl --assess --type execute`, and promotes under the exclusive promotion lock.
  - Dirty local builds (`<sha>-dirty`) and detached CLIs cannot spoof a settled green `main` build because exact 40-char equality rejects `-dirty`, `has_installed_app` enforces symlink pairing and `LoopflowSourceRevision`, and `is_settled_main_install` requires `InstallSource::Published` with a settled receipt and entry gate.
  - Outbound data and credentials are strictly reduced (read-only `gh run list` only on no-ops; no new auth, secrets, or telemetry). No `lf security-review` is required.

## What goes

- **Deleted/replaced symbol:** `has_release_app` in `rust/loopflow/src/lf/commands/install/published.rs` (replaced by `has_installed_app` handling `InstalledTarget::Release` and `InstalledTarget::Revision`).
- **Exclusions:** No changes to `install.rs` promotion state machine, `remote.rs`, `release/install.sh`, `swift/`, `scripts/`, or SQLite schema.

## Passes

This is a small, localized change — **1 pass**:

1. **Pre-download revision check and settled fast-path in `published.rs` + tests + doc note**
   - Introduce `InstalledTarget<'a>` (`Release(&'a str)`, `Revision(&'a str)`) in `rust/loopflow/src/lf/commands/install/published.rs`.
   - Replace `has_release_app` with `has_installed_app` (`CFBundleShortVersionString` for `Release`, `LoopflowSourceRevision` for `Revision`) and generalize `is_current` to accept `InstalledTarget`.
   - Add `is_settled_main_install` / `is_settled_main_install_at` and `store_frontier_is_current` (read-only `migrations::pending_install_migrations` when `current_exe` matches the canonical installed CLI; `inspect` preflight fallback when invoked from another binary).
   - Update `main_build` to return `Result<bool>`: on `!private`, check `is_settled_main_install` first (return `Ok(false)` with zero downloads/promotion), then `is_current` (reconcile in-place via `promote_build` and return `Ok(true)` with zero downloads), else download and promote as today (`Ok(true)`). Thread `updated` through `Selection::Revision` and `Selection::Stream(Stream::Dev)` in `published::install`.
   - Update the freshness sentence in `release/README.md`.
   - Add focused unit tests in `published::tests` covering:
     - `is_current` with `InstalledTarget::Revision` (CLI-only and macOS `Loopflow.app`: matching SHA, older SHA, dirty SHA, missing/stale/detached app, non-exact preflight).
     - `is_settled_main_install_at` (settled CLI-only and macOS app pass; missing receipt, missing gate, wrong `active.json` revision, wrong store path, pending migration, lingering `Concerto.app`, and detached symlink all return `false`).
     - End-to-end `main_build_at` / `main_build` with a stub `gh` that exits non-zero on `run download`, proving settled no-op succeeds without downloading and unsettled matching files reconcile without downloading.
   - Verify with focused Cargo tests (`published::tests`, `one_machine_tests`) and `cargo fmt --check`.
