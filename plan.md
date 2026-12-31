# Plan: Build source packages with the complete migration order (LOO-1026)

## Outcome & demo

Source snapshots without Git history (GitHub release archives, `git archive`, container source copies) and shallow checkouts build `loopflow-storage` and `lf` with the complete `origin/main` slug migration order and zero `LOOPFLOW_MIGRATION_ORDER` override. Release planning refuses to cut a tag whose `rust/loopflow-storage/migration-order.txt` lags `origin/main`, and the CI container source-packaging path writes and builds through `rust/loopflow-storage/migration-order.txt` directly.

**Headless acceptance check (demo):**

```bash
TMP="$(mktemp -d)"
git archive HEAD | tar -x -C "$TMP"
env $(env | grep '^LF_' | cut -d= -f1 | sed 's/^/-u /') \
  -u LOOPFLOW_MIGRATION_ORDER \
  CARGO_TARGET_DIR="$TMP/target" \
  LOOPFLOW_BUILD_PROVENANCE=release \
  LOOPFLOW_RELEASE_TAG=v0.0.1 \
  cargo build --manifest-path "$TMP/Cargo.toml" --offline -p loopflow --bin lf < /dev/null
"$TMP/target/debug/lf" --version                       # prints: lf 0.0.1
LF_HOME="$TMP/home" "$TMP/target/debug/lf" doctor --json \
  | python3 -c 'import json,sys; d=json.load(sys.stdin); assert d["store"]["unmerged_migrations"]==[], d["store"]'
```

Also verify a depth-1 shallow clone (`git clone --depth=1 file://$PWD "$TMP/shallow"`) compiles `loopflow-storage` with `LOOPFLOW_MIGRATION_ORDER` unset.

## Root cause & probe facts

- `rust/loopflow-storage/migration-order.txt` was last refreshed on `v0.16.0` (29 slugs). `origin/main` currently has **90** merged slug migrations (first 29 match identically; **61** are missing).
- Replaying the migrations in packaged order (`rust/loopflow-storage/migration-order.txt` + remaining slugs sorted alphabetically) currently fails with SQLite 3.53.1 on `clear_confirmed_tracker_action_errors.sql: no such table: tracker_actions`. Replaying in `origin/main` first-parent order succeeds across all 182 migrations (92 released + 90 slugs).
- Drift happened because `#2095` removed `lf repo release` and deleted `.lf/config.yaml`'s `release.targets.default.prepare` hook (`scripts/check_migrations.py --write-package-order`), while `#1951` retired crates.io `cargo package` verification. Nothing in `ci.yml`, `release.yml`, or `ci_release.py` checks `migration-order.txt` anymore.
- `scripts/test_task_installation.py` packs a Git-free source tarball for Docker, but places the generated order at `source/migration-order.txt` and passes `LOOPFLOW_MIGRATION_ORDER=/source/migration-order.txt`, bypassing `rust/loopflow-storage/migration-order.txt`.
- `rust/loopflow-storage/build.rs` and `rust/loopflow/build.rs` locate `.git` with `manifest.ancestors().find(|p| p.join(".git").exists())`. If a Git-free source archive is extracted beneath any unrelated outer Git repository (e.g., `target/` or a parent workspace), `build.rs` mistakenly treats it as a Git checkout instead of reading `migration-order.txt`. Also, the `None` branch in `rust/loopflow-storage/build.rs` skips `.map(str::trim).filter(|l| !l.is_empty())` unlike the other two branches.

## Noun inventory

| Noun | Disposition | Reason |
| --- | --- | --- |
| `rust/loopflow-storage/migration-order.txt` | **survives** | Checked-in snapshot of `origin/main` first-parent slug order; uniquely supplies merge order in Git-free source packages and shallow checkouts. Refreshed from 29 to 90 slugs. |
| `LOOPFLOW_MIGRATION_ORDER` | **survives** | Explicit build-time override for ad-hoc container/branch builds with unmerged migrations (`.lf/qa/installer.md`, `tests/e2e/install_bootstrap.py`). |
| `source/migration-order.txt` (in `scripts/test_task_installation.py`) | **deleted** | Replaced by writing the computed order directly to `source/rust/loopflow-storage/migration-order.txt` in the tarball and dropping both `LOOPFLOW_MIGRATION_ORDER` env overrides. |
| `scripts/check_migrations.py --write-package-order` | **survives** | Single writer of `rust/loopflow-storage/migration-order.txt` from full `origin/main` first-parent history. |
| `scripts/check_migrations.py --check-package-order` | **survives (new flag)** | Strict completeness check verifying `migration-order.txt` matches every slug in `origin/main` (or `--commit <rev>`), backed by `check_package_order_at()` reused by `ci_release.py`. |
| `migration_build::parse_order` | **collapsed** | Replaces three duplicated `.lines()` chains in `rust/loopflow-storage/build.rs` so all three order sources trim whitespace and ignore empty lines identically. |
| `merged_order_with_packaged` | **survives** | Shallow-clone order resolver seeding from `migration-order.txt` before reading available `origin/main` commits. |

Migration-only pieces: none (no SQLite schema changes; PR touches no `.sql` files).

## Source of truth & affected surfaces

- **Canonical source of truth:** `origin/main` first-parent Git history (`git log origin/main --first-parent --diff-merges=first-parent --no-renames --diff-filter=A --reverse`) over both historical (`rust/loopflow/src/store/migrations`) and current (`rust/loopflow-storage/src/migrations`) directories.
- **Packaged snapshot:** `rust/loopflow-storage/migration-order.txt`, written by `scripts/check_migrations.py --write-package-order`.
- **Consumers:**
  - `rust/loopflow-storage/build.rs` & `rust/loopflow-storage/src/migration_build.rs`:
    - `LOOPFLOW_MIGRATION_ORDER` set → read that file (panic on read error).
    - Workspace root (`manifest/../..`) has `.git` → full clone uses `origin/main` history; shallow clone seeds from `migration-order.txt` then appends available `origin/main` commits.
    - Workspace root has no `.git` → read `rust/loopflow-storage/migration-order.txt` directly (panic if missing/unreadable).
  - `rust/loopflow/build.rs`: scopes `.git` discovery to workspace root (`manifest/../..`) to match `loopflow-storage/build.rs`.
  - `scripts/check_migrations.py`:
    - Ordinary run (every PR & `main`): when `origin/main` is available, verifies `rust/loopflow-storage/migration-order.txt` exists (if present on `origin/main`), has no duplicates/blank corruption, and is an exact **prefix** of `origin/main` first-parent slug order. Keeping ordinary PR CI as a prefix check prevents merge-queue conflicts between concurrent migration PRs and avoids breaking `main` CI (`Packages (main)`) the instant a migration PR lands.
    - `--check-package-order`: verifies exact equality (zero missing slugs, zero extra slugs, exact order) against `origin/main`.
    - `check_package_order_at(commit, root)`: checks that `migration-order.txt` at `commit` equals `origin/main` first-parent order restricted to all slug migrations present at `commit` (no-op if `commit` has no slug migrations, e.g. minimal unit-test repos).
  - `scripts/ci_release.py` (`plan_release`): calls `check_migrations.check_package_order_at(commit, root=ROOT)` for `candidate`, `promote`, and `final`. Fails fast in the 5-minute `plan` job before launching native/macOS runners, printing `uv run python scripts/check_migrations.py --write-package-order`.
  - `scripts/test_task_installation.py`: populates `source/rust/loopflow-storage/migration-order.txt` in the container tarball via `_migration_order(repo)` (skipping the checkout's copy to avoid duplicate tar entries) and removes `LOOPFLOW_MIGRATION_ORDER` so every CI `task-installation` run compiles a Git-free source tree through the packaged-order path.
  - `scripts/check_architecture.py` & `scripts/benchmarks/crate-rebuild/run.py`: existing consumers of `rust/loopflow-storage/migration-order.txt`; benefit automatically with no code changes.
  - Docs: `release/README.md`, `docs/dev/reference.md`, `.lf/qa/release.md` (add `check_migrations.py` to the probe copy line).

## Boundaries & security

- **Install & release publishing:** `scripts/ci_release.py plan` remains strictly read-only (`contents: read`, `actions: read`) and inspects only local Git objects from the `fetch-depth: 0` checkout; no workflow permissions, secrets, or release artifacts change.
- **Git-free build isolation:** scoping `.git` lookup to workspace root (`manifest/../..`) prevents an extracted source archive placed inside an unrelated outer Git repo from reading an outer repo's `origin/main` ref or Git metadata.
- **Latency & scale:** `check_package_order_at` runs one `git ls-tree`, one `git log --first-parent --diff-filter=A`, and one `git show` (~50 ms on this repo).
- `lf security-review` is not required (no auth, secrets, outbound data, or untrusted network/user parser changes).

## What goes

- In `scripts/test_task_installation.py`: delete the extra `source/migration-order.txt` tar member and both `LOOPFLOW_MIGRATION_ORDER=/source/migration-order.txt` environment overrides.
- In `docs/dev/reference.md`: remove the obsolete "Release preparation records..." reference to deleted `lf repo release`.
- **Exclusions:**
  - Do not require migration PRs to edit `rust/loopflow-storage/migration-order.txt` (would reintroduce merge-queue conflicts that slug migrations eliminated).
  - Do not add a bot-commit workflow pushing to `main`.
  - Keep `.lf/qa/installer.md` and `tests/e2e/install_bootstrap.py` `LOOPFLOW_MIGRATION_ORDER` docs intact for ad-hoc branch container builds with unmerged migrations.

## Passes

### Pass 1 — Refresh packaged order, harden Git-free/shallow `build.rs`, prove Git-free build
1. Run `uv run python scripts/check_migrations.py --write-package-order` to refresh `rust/loopflow-storage/migration-order.txt` to all 90 merged slugs.
2. Update `rust/loopflow-storage/build.rs`, `rust/loopflow-storage/src/migration_build.rs`, and `rust/loopflow/build.rs`:
   - Scope `.git` lookup to workspace root (`manifest.parent().and_then(Path::parent)`).
   - Unify order-file parsing via `migration_build::parse_order` across all three branches in `rust/loopflow-storage/build.rs`.
   - Add unit tests in `migration_build.rs` for `parse_order` and shallow-clone (`git clone --depth=1`) ordering with stale vs complete `packaged` order.
3. Run the headless acceptance check (demo): build `lf` from `git archive HEAD` (and inside a subdir of a disposable outer Git repo) with `LOOPFLOW_MIGRATION_ORDER` unset and `LOOPFLOW_BUILD_PROVENANCE=release LOOPFLOW_RELEASE_TAG=v0.0.1`, plus a depth-1 shallow clone check.

### Pass 2 — Enforce freshness in migration checks, release planning, and source packaging
1. `scripts/check_migrations.py`:
   - Add prefix-integrity validation of `rust/loopflow-storage/migration-order.txt` (and deletion refusal when present on `origin/main`) in ordinary checks.
   - Add `check_package_order_at(commit, root)` and `--check-package-order` CLI flag.
2. `scripts/ci_release.py`:
   - Call `check_migrations.check_package_order_at(commit, root=ROOT)` in `plan_release` for `candidate`, `promote`, and `final`.
3. `scripts/test_task_installation.py`:
   - Write `_migration_order(repo)` to `source/rust/loopflow-storage/migration-order.txt` in the tarball (skipping the checkout's copy) and drop `source/migration-order.txt` + `LOOPFLOW_MIGRATION_ORDER=/source/migration-order.txt`.
4. Add unit tests in `python/tests/test_check_migrations.py`, `python/tests/test_ci_release.py`, `python/tests/test_task_installation.py`, and `python/tests/test_build_provenance.py` (extracted tree nested under an outer Git repo).
5. Update `release/README.md`, `docs/dev/reference.md`, and `.lf/qa/release.md`.
6. Run `scripts/check_migrations.py`, `scripts/check_migrations.py --check-package-order`, `scripts/check_architecture.py`, `scripts/check_repo_rules.py`, focused pytest files, and `cargo test -p loopflow-storage --lib migration_build::`.
