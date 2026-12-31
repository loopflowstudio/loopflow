# Plan: Build source packages with the complete migration order (LOO-1026)

## Outcome & demo

A build takes its slug order from exactly one of two places: full `origin/main` history, or `rust/loopflow-storage/migration-order.txt`. Every tree that leaves the repository as a package carries a complete file: release planning refuses to cut a tag whose file lags, and the CI container tarball writes the file at its real path. Those trees build `loopflow-storage` and `lf` with zero `LOOPFLOW_MIGRATION_ORDER` override.

Between tags the checked-in file is allowed to trail `origin/main` (42 slugs merged in the last 30 days; the file is behind within a day of any refresh). A Git-free or shallow snapshot of such a commit treats unlisted slugs as unmerged, and when they do not apply the build names them and the two remedies (`git fetch --unshallow`, or `LOOPFLOW_MIGRATION_ORDER`). It never invents an order for them.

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

Also verify a depth-1 shallow clone (`git clone --depth=1 file://$PWD "$TMP/shallow"`) compiles `loopflow-storage` with `LOOPFLOW_MIGRATION_ORDER` unset, and that the same clone with the last line of `migration-order.txt` removed reports that slug in `cargo:unmerged` (not as merged).

## Root cause & probe facts

- `rust/loopflow-storage/migration-order.txt` was last refreshed on `v0.16.0` (29 slugs). `origin/main` currently has **90** merged slug migrations (first 29 match identically; **61** are missing).
- Replaying the migrations in packaged order (`rust/loopflow-storage/migration-order.txt` + remaining slugs sorted alphabetically) currently fails with SQLite 3.53.1 on `clear_confirmed_tracker_action_errors.sql: no such table: tracker_actions`. Replaying in `origin/main` first-parent order succeeds across all 182 migrations (92 released + 90 slugs).
- Drift happened because `#2095` removed `lf repo release` and deleted `.lf/config.yaml`'s `release.targets.default.prepare` hook (`scripts/check_migrations.py --write-package-order`), while `#1951` retired crates.io `cargo package` verification. Nothing in `ci.yml`, `release.yml`, or `ci_release.py` checks `migration-order.txt` anymore.
- `scripts/test_task_installation.py` packs a Git-free source tarball for Docker, but places the generated order at `source/migration-order.txt` and passes `LOOPFLOW_MIGRATION_ORDER=/source/migration-order.txt`, bypassing `rust/loopflow-storage/migration-order.txt`.
- `rust/loopflow-storage/build.rs` and `rust/loopflow/build.rs` locate `.git` with `manifest.ancestors().find(|p| p.join(".git").exists())`. If a Git-free source archive is extracted beneath any unrelated outer Git repository (e.g., `target/` or a parent workspace), `build.rs` mistakenly treats it as a Git checkout instead of reading `migration-order.txt`. Also, the `None` branch in `rust/loopflow-storage/build.rs` skips `.map(str::trim).filter(|l| !l.is_empty())` unlike the other two branches.

- `v0.16.1` shipped with 29 of its 52 slugs listed: the newest published tag archive already cannot build in merge order.
- In a shallow clone `git log --diff-filter=A` reports every file in the boundary commit as added, in path order. Probe: `git clone --depth=1` of `main` lists all 90 slugs alphabetically. `merged_order_with_packaged` appends those after the packaged seed and `order_catalog` marks them `merged: true`, so a stale file in a shallow clone yields a fabricated order that passes the `LOOPFLOW_RELEASE_TAG` unmerged check (or fails to apply, as QA saw on `graph_process_task`). When `origin/main` is absent the same function returns an empty order and ignores the file entirely.
- The first-parent order is computed four times: `migration_build.rs`, `check_migrations.py::Catalog`, `test_task_installation.py::_migration_order`, `check_architecture.py`.

## Noun inventory

| Noun | Disposition | Reason |
| --- | --- | --- |
| `rust/loopflow-storage/migration-order.txt` | **survives** | Checked-in snapshot of `origin/main` first-parent slug order; uniquely supplies merge order in Git-free source packages and shallow checkouts. Refreshed from 29 to 90 slugs. |
| `LOOPFLOW_MIGRATION_ORDER` | **survives** | Explicit build-time override for ad-hoc container/branch builds with unmerged migrations (`.lf/qa/installer.md`, `tests/e2e/install_bootstrap.py`). |
| `source/migration-order.txt` (in `scripts/test_task_installation.py`) | **deleted** | Replaced by writing the computed order directly to `source/rust/loopflow-storage/migration-order.txt` in the tarball and dropping both `LOOPFLOW_MIGRATION_ORDER` env overrides. |
| `scripts/check_migrations.py --write-package-order` | **survives** | Single writer of `rust/loopflow-storage/migration-order.txt` from full `origin/main` first-parent history. |
| `scripts/check_migrations.py --check-package-order` | **not added** | A second entrance to one check. `ci_release.py plan` is the only caller that needs the answer; a person previews with `--write-package-order` and `git diff --exit-code rust/loopflow-storage/migration-order.txt`. |
| `check_migrations.check_package_order_at(commit, root)` | **survives (new function)** | The one completeness check: the file at `commit` equals the slug order of `commit`'s own first-parent history. Called by `ci_release.py::plan_release`. |
| `test_task_installation._migration_order` | **collapsed** | Same computation as the slug part of `Catalog.ordered()` (merged in first-parent order, then the rest by name). `Catalog` takes the repository root and ref; the tarball, `--write-package-order` and `check_package_order_at` all read it. |
| `migration_build::parse_order` | **collapsed** | Replaces three duplicated `.lines()` chains in `rust/loopflow-storage/build.rs` so all three order sources trim whitespace and ignore empty lines identically. |
| `merged_order_with_packaged` | **deleted** | Its shallow branch appends the boundary commit's fake additions after the seed. A shallow checkout reads `migration-order.txt` only, like a Git-free tree; `merged_order` goes back to being the one Git reader and refuses a shallow repository. |
| shallow checkout as a third order source | **deleted** | Two sources remain: full history, or the file. |

Migration-only pieces: none (no SQLite schema changes; PR touches no `.sql` files).

## Source of truth & affected surfaces

- **Canonical source of truth:** `origin/main` first-parent Git history (`git log origin/main --first-parent --diff-merges=first-parent --no-renames --diff-filter=A --reverse`) over both historical (`rust/loopflow/src/store/migrations`) and current (`rust/loopflow-storage/src/migrations`) directories.
- **Packaged snapshot:** `rust/loopflow-storage/migration-order.txt`, written by `scripts/check_migrations.py --write-package-order`.
- **Consumers:**
  - `rust/loopflow-storage/build.rs` & `rust/loopflow-storage/src/migration_build.rs`:
    - `LOOPFLOW_MIGRATION_ORDER` set → read that file (panic on read error).
    - Workspace root (`manifest/../..`) has `.git` with full history → `origin/main` first-parent order.
    - Otherwise (no `.git`, or a shallow repository) → read `rust/loopflow-storage/migration-order.txt` (panic if missing/unreadable). Slugs it does not list are unmerged, ordered by name.
    - When the order came from the file and `apply_catalog` fails while unlisted slugs exist, the panic names those slugs, says the packaged order trails `origin/main`, and gives `git fetch --unshallow` and `LOOPFLOW_MIGRATION_ORDER` as remedies.
  - `rust/loopflow/build.rs`: scopes `.git` discovery to workspace root (`manifest/../..`) to match `loopflow-storage/build.rs`.
  - `scripts/check_migrations.py`:
    - Ordinary run (every PR & `main`): when `origin/main` is available, verifies `rust/loopflow-storage/migration-order.txt` exists and is an exact **prefix** of `origin/main` first-parent slug order (one rule: a missing file, a duplicate, a blank or a reordering all fail as "not a prefix"). Keeping ordinary PR CI as a prefix check prevents merge-queue conflicts between concurrent migration PRs and avoids breaking `main` CI (`Packages (main)`) the instant a migration PR lands.
    - `check_package_order_at(commit, root)`: checks that `migration-order.txt` at `commit` equals the slug order of `commit`'s first-parent history (no-op if `commit` has no slug migrations, e.g. minimal unit-test repos). `plan_release` calls it after its ancestor-of-`origin/main` check, so this is `origin/main`'s order.
    - `Catalog` takes the repository root and ref (`Catalog.of_checkout(root, ref="origin/main")` and `catalog.slugs()`), so `--write-package-order`, `check_package_order_at`, the container tarball, and `.lf/qa/installer.md` all share one order computation.
  - `scripts/ci_release.py` (`plan_release`): calls `check_migrations.check_package_order_at(commit, root=ROOT)` for `candidate`, `promote`, and `final`. Fails fast in the 5-minute `plan` job before launching native/macOS runners, printing `uv run python scripts/check_migrations.py --write-package-order`. The refresh lands as its own PR and the cut names that commit; a migration that merges ahead of it in the queue means one more refresh (recorded in `release/README.md`).
  - `scripts/test_task_installation.py`: populates `source/rust/loopflow-storage/migration-order.txt` in the container tarball from `check_migrations.Catalog` (unmerged branch slugs included by name, as today; skipping the checkout's copy to avoid duplicate tar entries) and removes `LOOPFLOW_MIGRATION_ORDER` so every CI `task-installation` run compiles a Git-free source tree through the packaged-order path.
  - `scripts/check_architecture.py` & `scripts/benchmarks/crate-rebuild/run.py`: existing consumers of `rust/loopflow-storage/migration-order.txt`; no code changes here (see Deferred findings for `check_architecture.py`'s copy of the shallow seed).
  - Docs: `release/README.md`, `docs/dev/reference.md`, `.lf/qa/release.md` (add `check_migrations.py` to the probe copy line; its stamped-build note says a shallow checkout needs `git fetch --unshallow` or `LOOPFLOW_MIGRATION_ORDER`), `.lf/qa/installer.md` (its `t._migration_order` one-liner moves to the shared `Catalog`), `rust/loopflow-storage/src/MIGRATIONS.md` (shallow reads the file only).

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
   - Reduce `emit_migration_catalog` to two order sources (override file or packaged file through one `migration_build::parse_order`; full Git history through `merged_order`). Delete `merged_order_with_packaged`; a shallow repository takes the packaged-file branch.
   - Name unlisted slugs and both remedies when a file-ordered catalog fails to apply.
   - Add unit tests in `migration_build.rs` for `parse_order` and for a depth-1 clone: a complete file gives merge order with every slug merged; a file missing its last slug reports that slug unmerged.
3. Run the headless acceptance check (demo): build `lf` from `git archive HEAD` (and inside a subdir of a disposable outer Git repo) with `LOOPFLOW_MIGRATION_ORDER` unset and `LOOPFLOW_BUILD_PROVENANCE=release LOOPFLOW_RELEASE_TAG=v0.0.1`, plus a depth-1 shallow clone check.

### Pass 2 — Enforce freshness in migration checks, release planning, and source packaging
1. `scripts/check_migrations.py`:
   - Add the exists-and-is-a-prefix rule for `rust/loopflow-storage/migration-order.txt` to ordinary checks.
   - Give `Catalog` a root and ref; add `check_package_order_at(commit, root)`. No new CLI flag.
2. `scripts/ci_release.py`:
   - Call `check_migrations.check_package_order_at(commit, root=ROOT)` in `plan_release` for `candidate`, `promote`, and `final`.
3. `scripts/test_task_installation.py`:
   - Write the shared `Catalog` slug order to `source/rust/loopflow-storage/migration-order.txt` in the tarball (skipping the checkout's copy), delete `_migration_order`, and drop `source/migration-order.txt` + `LOOPFLOW_MIGRATION_ORDER=/source/migration-order.txt`. A checkout without `origin/main` still yields every slug by name.
4. Add unit tests in `python/tests/test_check_migrations.py`, `python/tests/test_ci_release.py`, `python/tests/test_task_installation.py`, and `python/tests/test_build_provenance.py` (extracted tree nested under an outer Git repo).
5. Docs updated in place before implementation (keep in sync if any command/signature changes):
   - `release/README.md`
   - `rust/loopflow-storage/src/MIGRATIONS.md`
   - `docs/dev/reference.md`
   - `.lf/qa/release.md`
   - `.lf/qa/installer.md`
6. Run `scripts/check_migrations.py`, `scripts/check_migrations.py --write-package-order` followed by `git diff --exit-code rust/loopflow-storage/migration-order.txt`, `scripts/check_architecture.py`, `scripts/check_repo_rules.py`, focused pytest files, and `cargo test -p loopflow-storage --lib migration_build::`.

## Deferred findings

For `ship-review`; none blocks this outcome.

- **The file is stale between tags by design.** At 42 merged slugs in 30 days, a shallow or Git-free snapshot of `main` trails within a day of a refresh; this plan makes that fail by name instead of fixing it. Keeping it current needs either migration PRs appending their own slug (rejected above: merge-queue conflicts, about 1.4 migration PRs a day) or a job that opens a refresh PR after each migration merge (new workflow with PR-write permission; roughly a day). Separate outcome if mid-cycle shallow builds turn out to matter.
- **`scripts/check_architecture.py` (line 440–475) repeats the shallow seed-then-append** and can order its schema replay by the same fabricated additions. Point it at `check_migrations.Catalog` or the packaged file only; about an hour, separate outcome.
- **The refresh PR can lose a merge-queue race** to a migration PR and need one more refresh before the cut. Note, not a fix: observed cost is one extra PR.
- **GitHub tag archives are the only published source package**; no release asset carries source. If archives stop mattering, `migration-order.txt` and the release-plan check could go and the container tarball would be the sole writer. Challenge to a kept constraint, no action.
