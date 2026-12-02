# LOO-1142: Discover nested Cargo targets when seeding fresh worktrees

## User-visible outcome

`scripts/build_cache.py` seeds each tracked Cargo workspace's own `target/`
directory (`managym/target` in Manabot, `target` in Loopflow) instead of
always writing to repository-root `target/`. `status` and `status --json`
report the seeded relative target alongside the sibling source and commit.
`scripts/benchmarks/crate-rebuild/cochange.py` accepts `--path` (default
`rust`) so repositories with nested Rust trees can produce their co-change
receipt. Linux target seeding (btrfs/XFS reflink) and cold fallback (ext4)
are verified on a real Linux Machine, closing the gap folded from LOO-1074.

Aligned with `.lf/wave/foundations/GOAL.md`: fast, deterministic local builds
with honest status reporting and no broken platform paths.

## Done when

- A fresh worktree in a repository whose tracked `Cargo.lock` lives in a
  subdirectory (e.g. `managym/Cargo.lock`) seeds `managym/target/debug`,
  leaves repository-root `target/` untouched, reports
  `seed.target == "managym/target"` in `status --json` and
  `seed     managym/target from <relpath> at <commit>` in `status`, and
  reuses its seeded dependency units on the first `cargo build`.
- A root-workspace repository (Loopflow) and a repository without a tracked
  `Cargo.lock` keep seeding `target/debug` and reporting
  `seed.target == "target"` under both Cargo target layouts (Homebrew Cargo
  and Cargo 1.100).
- `cochange.py --path managym` samples `.rs` changes under `managym` while
  keeping `--path rust` as the default.
- On Linux, `build_cache.py install` + sibling worktree creation +
  `build_cache.py status` + `cargo build -v -p loopflow --bin lf` is
  observed on both a reflink-capable filesystem (btrfs/XFS: `seed` line
  present, workspace-only `Compiling` count) and a non-reflink filesystem
  (ext4: `seed     none`, no partial `target/`, clean cold build), with any
  Linux bug fixed and covered by tests.

## Demo

Nested workspace (macOS or Linux reflink):

```bash
uv run python scripts/build_cache.py install
git worktree add --detach ../repo.try-seed HEAD && cd ../repo.try-seed
uv run python scripts/build_cache.py status
# seed     managym/target from ../repo at <short-sha>
uv run python scripts/build_cache.py status --json | jq .seed
# { "source": ".../repo", "commit": "<short-sha>", "target": "managym/target" }
(cd managym && cargo build -v)
# third-party crates report Fresh; workspace crates report Compiling
```

Co-change receipt for a nested Rust directory:

```bash
uv run python scripts/benchmarks/crate-rebuild/cochange.py --path managym --revision HEAD --count 80
```

Linux check (on a rented Linux Machine):

```bash
uv run python scripts/build_cache.py install
git worktree add --detach ../loopflow.linux-seed HEAD && cd ../loopflow.linux-seed
uv run python scripts/build_cache.py status
cargo build -v -p loopflow --bin lf 2>&1 | grep -cE '^\s+Compiling '
```

## Acceptance check

1. Local macOS unit + integration tests under both Cargo layouts:
   ```bash
   uv run pytest python/tests/test_build_cache.py python/tests/test_crate_test_loop.py
   PATH="$HOME/.rustup/toolchains/stable-aarch64-apple-darwin/bin:$PATH" \
     uv run pytest python/tests/test_build_cache.py
   ```
   Expected: all tests pass, including nested workspace seeding, stale root
   `target/` isolation, legacy `.loopflow-seed` backfill, sparse checkout
   skip, root `seed.target == "target"`, and `cochange.py --path`.
2. `cochange.py` smoke on Loopflow (default `rust`) and Manabot
   (`--path managym`): exits 0 with valid JSON matching the selected path.
3. Linux reflink and ext4 checks recorded with exact `df -T`, `status` seed
   line, and `Compiling` count from `cargo build -v -p loopflow --bin lf`
   (reflink: workspace-only count; ext4: full cold count, `seed     none`,
   no leftover staging/target directory).

## Current branch state

Commit `60a0d78d` on this branch already applied the base patch from
`~/.cache/loopflow/mtg-587-workspace-target.patch`, added
`test_a_nested_workspace_seeds_its_own_target` in
`python/tests/test_build_cache.py`, added `--path` to
`scripts/benchmarks/crate-rebuild/cochange.py`, and updated
`scripts/testing.md` and `scripts/benchmarks/crate-rebuild/README.md`.
All 46 existing tests in `test_build_cache.py` and `test_crate_test_loop.py`
pass on macOS.

Findings from kickoff inspection that still need work:

1. **Unconditional `Path("target")` in `_targets()` (`scripts/build_cache.py:165-171`).**
   Commit `60a0d78d` changed `_targets()` to return
   `sorted({Path("target"), *(directory / "target" for directory in locks)})`
   so the existing lockfile-less unit-directory test keeps passing. Always
   including `Path("target")` causes three problems when tracked nested
   `Cargo.lock` files exist:
   - In a nested-only repo whose workspace sorts after `"target"` (e.g.
     `workspace/Cargo.lock`), a stale root `target/.loopflow-seed` written
     by an older hook shadows `workspace/target/.loopflow-seed` in
     `seed_record()`.
   - In Manabot's `scripts/bench_card_rebuild.py:835-840` (`machine_cache`),
     the cold arm expects `result["seed"] == None`; any stale root
     `target/.loopflow-seed` breaks that check with
     `"cache status and the benchmark target disagree about the seed"`.
   - Every Manabot checkout scans all ~87 sibling worktrees twice (once for
     `managym/target`, once for a nonexistent root `target`).
   Fix: fall back to `[Path("target")]` **only** when `locks` is empty:
   `return sorted(directory / "target" for directory in locks) or [Path("target")]`.
2. **Sparse checkout parent guard (`scripts/build_cache.py:232-235`).**
   `git ls-files` reports tracked `Cargo.lock` entries even when a sparse
   checkout omits their parent directory (`_oldest_checkout_mtime` already
   handles sparse omissions at line 195). Calling `target.mkdir()` when
   `target.parent` is absent raises `FileNotFoundError` and aborts
   subsequent targets. Guard with `if not target.parent.is_dir() or os.path.lexists(target): return None`.
3. **Stale QA notes (`.lf/qa/build-cache.md`).**
   Line 14 still references `target/.loopflow-seed` and `seed     from …`;
   line 29 still calls `b._seed_sources(root)` with one argument instead of
   `b._seed_sources(root, relative)`.
4. **Missing test coverage.**
   - `test_new_worktree_reuses_a_siblings_dependencies_and_rebuilds_its_own`
     does not assert `seed["target"] == "target"` or the `status` seed line.
   - No test checks that a nested-only repo ignores a stale root
     `target/.loopflow-seed` or root `target/debug` (especially when the
     nested workspace name sorts after `"target"`, e.g. `workspace/Cargo.lock`).
   - No test checks legacy `.loopflow-seed` records lacking a `"target"` key.
   - No test checks sparse-checkout missing parent directory handling.
   - No test exercises `cochange.py` default `rust` vs `--path`.
5. **Linux verification (LOO-1074) not yet run.**
   Two latent Linux risks identified from reading `scripts/build_cache.py`
   and `rust/loopflow-execution/src/rental/sandbox.py`:
   - `cache_status` calls `subprocess.run(["ps", "-p", str(pid), "-o", "etime="])`
     (`scripts/build_cache.py:507-509`). Minimal `ubuntu:24.04` images in
     `sandbox.py:39-41` do not install `procps`; if `ps` is missing,
     `status` will fail with `FileNotFoundError` whenever a daemon is
     running.
   - `cache_status` compares `os.readlink(f"/proc/{pid}/exe") != str(wrapper)`
     (`scripts/build_cache.py:501,511`); if `$HOME` or the install path
     traverses a symlink, comparing unresolved `wrapper` against resolved
     `/proc/<pid>/exe` will falsely report a socket-owner mismatch.
   - Modal sandboxes (configured as `modal` in `lf machine ondemand list`)
     run inside container sandboxes that may not support btrfs/XFS reflinks
     or `mount(2)` loopback images; probe `df -T` and `cp -a --reflink=always`
     first so we know whether Modal covers the non-reflink fallback or the
     reflink arm, and cover the other arm on a real-kernel Linux box (or
     loopback-capable Linux VM) rather than skipping either half.

## Source of truth

- **Workspace targets**: tracked `Cargo.lock` files via
  `git ls-files -z Cargo.lock "*/Cargo.lock"` (Git pathspec `*` matches
  arbitrary depth, verified for `a/b/c/Cargo.lock`), mapping each lockfile
  parent to `<parent>/target`. Falls back to `[Path("target")]` only when
  no `Cargo.lock` is tracked.
- **Seed receipt**: `<relative_target>/.loopflow-seed` containing JSON
  `{"source": "<abs-path>", "commit": "<10-char-sha>|null", "target": "<posix-relative-target>"}`.
  `seed_record(root)` reads the first present marker across `_targets(root)`
  and fills `"target"` if an older hook omitted it.
- **Status wire shape**: `build_cache.py status --json` exposes `"seed"` as
  that single dict or `null`.

## Design choices (made for review)

- **Fallback-only root `target/` in `_targets()`** (passed over: always
  unioning `Path("target")` as in commit `60a0d78d`). Avoids root-shadowing
  in nested-only repos whose directory sorts after `"target"`, matches
  Manabot's cold-arm equality check (`bench_card_rebuild.py:837`), and
  halves worktree scans on nested-only repos while keeping lockfile-less
  root repos working.
- **Keep single `seed` dict on `status --json`** (passed over: replacing
  with a `seeds` list). Required by Manabot's `docs/development.md` and
  `bench_card_rebuild.py:837,915`, and explicitly specified in the brief.
- **Keep `cochange.py`'s `(#` PR-title filter** (passed over: removing the
  filter or adding a flag for merge commits). Matches the brief's exact
  scope (`--path`, default `rust`). Note from probing `~/src/manabot`:
  Manabot's recent landings use local merge commits without `(#NNN)`, so
  `--count 80` currently matches only 2 older PR commits there; left as-is
  unless Manabot asks to change PR selection.

## Affected surfaces and consumers

- `scripts/build_cache.py` — `_targets`, `_seed_sources`, `seed_target`,
  `_seed_target`, `seed_record`, `cache_status` (Linux `ps`/symlink check),
  `main` status output.
- `scripts/benchmarks/crate-rebuild/cochange.py` — `--path` argument
  (default `rust`).
- `scripts/benchmarks/crate-rebuild/seed_probe.py` & `report.py` — read
  `seed_record(tree)`; compatible because Loopflow has root `Cargo.lock`
  and existing fields (`source`, `commit`) are unchanged.
- `python/tests/test_build_cache.py` & `python/tests/test_crate_test_loop.py`
  — unit and integration tests for nested/root/legacy/sparse seeding and
  `cochange.py --path`.
- `scripts/testing.md`, `scripts/benchmarks/crate-rebuild/README.md`,
  `.lf/qa/build-cache.md` — docs and QA instructions.
- External consumer (read-only reference): `~/src/manabot`
  `scripts/bench_card_rebuild.py` and `docs/development.md` (already expect
  `seed.target == "managym/target"` and `seed     managym/target from …`).

## Absent and error states

- **No tracked `Cargo.lock`**: `_targets(root)` returns `[Path("target")]`;
  if no sibling has a built `target/debug`, seeding is a no-op and `status`
  reports `seed     none` (`"seed": null`).
- **Sparse checkout omitting a nested workspace**: `_seed_target` skips the
  missing parent directory without failing other workspaces.
- **Pre-LOO-1142 `.loopflow-seed` without `"target"`**: `seed_record`
  populates `"target": relative.as_posix()`.
- **Non-reflink filesystem (ext4 / overlay / cross-device)**: `_clone`
  raises `OSError` or `subprocess.CalledProcessError`; `_clone_debug`
  removes `debug.seeding` and empty `target/`, leaving a clean cold target;
  the `post-checkout` hook swallows the error (`|| :`) so checkout succeeds.
- **Missing `ps` on minimal Linux image**: if confirmed during Pass 2,
  compute uptime from `/proc/<pid>/stat` (or treat missing `ps` cleanly)
  instead of crashing `status`.

## Operational boundary

- Nested-only repos perform one `git ls-files` plus one worktree scan per
  tracked `Cargo.lock` (no extra root scan).
- Rented Linux verification uses a bounded rental (`--hours 1 --max-usd 1`)
  and returns it with `lf machine end <name>` immediately after collecting
  receipts.

## Security and privacy

No auth, credential forwarding, telemetry, or deployment changes. Linux
verification uses existing `lf machine ondemand` admission. `lf
security-review` is not required.

## Exclusions

- Multi-workspace `seeds` array in `status --json` (deferred; would break
  Manabot's current single-record consumer).
- Changing `cochange.py`'s `(#` PR filter or `application_module_touches`
  heuristic for non-Loopflow repos.
- Reinstalling `~/src/manabot/.git/hooks` (post-merge/release operational
  step after LOO-1142 ships, per comment `c73723af`).

## What goes

- Unconditional `Path("target")` union in `_targets()` from commit
  `60a0d78d` (replaced by fallback-only `or [Path("target")]`).
- Outdated `seed     from …` and single-arg `_seed_sources(root)`
  instructions in `.lf/qa/build-cache.md`.

## Passes

### Pass 1 — Tighten nested discovery, tests, and QA docs

- Refine `_targets()` to `sorted(directory / "target" for directory in locks) or [Path("target")]` and add the `target.parent.is_dir()` guard in `_seed_target()`.
- Update `.lf/qa/build-cache.md` to match the new `seed <target> from …` output and `_seed_sources(root, relative)` signature.
- Add tests in `python/tests/test_build_cache.py` for:
  - root workspace `seed["target"] == "target"` and `status` seed line,
  - nested-only repo (`workspace/Cargo.lock`, sorting after `"target"`) ignoring a stale root `target/.loopflow-seed` and root `target/debug`,
  - legacy `.loopflow-seed` missing `"target"`,
  - sparse checkout with missing nested workspace parent.
- Add a focused test in `python/tests/test_crate_test_loop.py` verifying `cochange.py` default `rust` vs `--path managym`.
- Run `test_build_cache.py` and `test_crate_test_loop.py` under both Homebrew Cargo and rustup `stable` (Cargo 1.100).

### Pass 2 — Linux reflink and ext4 verification (LOO-1074)

- Rent a Linux Machine (`lf machine ondemand rent modal --hours 1 --max-usd 1`, or a loopback-capable Linux box if Modal's container FS cannot mount btrfs/XFS) and check `df -T` plus `cp -a --reflink=always`.
- Run `scripts/build_cache.py install`, build `lf` once in the source checkout, add a sibling worktree, and record:
  - `scripts/build_cache.py status` (including the `seed` line and daemon status),
  - `Compiling` count from `cargo build -v -p loopflow --bin lf`.
- Verify both Linux arms:
  - **Reflink (btrfs or XFS with `reflink=1`)**: seeded `target/debug`, `status` shows `seed     target from …`, `cargo build -v -p loopflow --bin lf` compiles only workspace crates.
  - **Non-reflink (ext4)**: hook stays silent, no `target/` created, `status` shows `seed     none`, `cargo build -v -p loopflow --bin lf` builds cold cleanly.
- Fix any Linux-only failure exposed in `scripts/build_cache.py` (e.g. missing `ps` or `/proc/<pid>/exe` symlink resolution) with unit tests, record the exact Linux receipts in `scratch/` / PR notes, and return the rented Machine via `lf machine end`.
