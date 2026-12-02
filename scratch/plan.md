# LOO-1142: Discover nested Cargo targets when seeding fresh worktrees

## Outcome

`scripts/build_cache.py` seeds each tracked Cargo workspace's own `target/`
(`managym/target` in Manabot, `target` in Loopflow) instead of always the
repository root. `status` / `status --json` report the seeded relative target
with source and commit. `cochange.py --path` (default `rust`) produces a real
co-change receipt for Manabot. Linux seeding is observed on one rented Linux
Machine (folded from LOO-1074).

## Done when

- A fresh worktree in a repository whose only tracked `Cargo.lock` is nested
  (`managym/Cargo.lock`) seeds `managym/target/debug`, leaves root `target/`
  absent, reports `seed.target == "managym/target"` in `status --json` and
  `seed     managym/target from <relpath> at <commit>` in `status`, and
  reuses seeded dependency units on the first `cargo build`.
- A root-workspace repository (Loopflow) and one with no tracked `Cargo.lock`
  keep seeding `target/debug` and report `seed.target == "target"`, under
  both Homebrew Cargo and Cargo 1.100 layouts.
- A `.loopflow-seed` written by the older hook (no `"target"` key) still
  prints a `status` seed line.
- `cochange.py --path managym` on a history landed by merge commits counts
  those landings; `--path` defaults to `rust`.
- On one rented Linux Machine: `build_cache.py install`, a sibling worktree,
  `status` seed line and the `Compiling` count of
  `cargo build -v -p loopflow --bin lf` are recorded with `df -T`. Any Linux
  bug seen there is fixed with a test.

## Branch state

`60a0d78d` applied the base patch: `_targets()` discovers tracked lockfiles,
`_seed_target(root, relative)` per target, `seed_record` fills `"target"`
from the record's location (this one line is all "legacy record" support),
`test_a_nested_workspace_seeds_its_own_target`, `cochange.py --path`, and
doc updates in `scripts/testing.md` and the crate-rebuild README. 46 tests
in `test_build_cache.py` + `test_crate_test_loop.py` pass on macOS.

## Docs (updated for chosen direction)

- `scripts/testing.md`: nested `Cargo.lock` discovery with root `target/` fallback only when no lockfile is tracked, `status` / `status --json` `seed.target`, and cold-build removal for nested targets.
- `scripts/benchmarks/crate-rebuild/README.md`: `cochange.py --path` (default `rust`) counting both squash PRs and merge commits with an example invocation.
- `.lf/qa/build-cache.md`: `<target>/.loopflow-seed`, `seed     <target> from …`, nested-only root absence, and `_seed_sources(root, relative)` (completes review target 5).

## Review targets (next pass)

From `scratch/concept-review.html` (reviewed before the build pass).

1. `_targets()` (`scripts/build_cache.py:165-171`) returns
   `sorted(d / "target" for d in locks) or [Path("target")]`: root target only
   when no lockfile is tracked. Nested repos never scan for or read a root
   target. Existing nested test's `not (tree / "target").exists()` stays the
   check.
2. `cochange.py` no longer skips first-parent commits lacking `(#` in the
   title (`scripts/benchmarks/crate-rebuild/cochange.py:24-25`). A test in
   `python/tests/test_crate_test_loop.py` builds a merge-commit history with
   `.rs` changes under two directories and asserts default `rust` vs
   `--path <dir>` select the right files and count the merge landings.
3. The root-workspace test
   (`test_new_worktree_reuses_a_siblings_dependencies_and_rebuilds_its_own`)
   asserts `seed["target"] == "target"` and the `seed     target from …`
   status line.
4. One test: a `.loopflow-seed` without `"target"` yields a status seed line
   (no `KeyError`) and `seed_record(...)["target"]` set from its location.
5. `.lf/qa/build-cache.md` matches the code: `<target>/.loopflow-seed`,
   `seed     <target> from …`, `_seed_sources(root, relative)`.
6. Linux receipt recorded in the PR body (see Pass 2).

## Design choices (marked for ship-review)

- **Root target only as fallback.** Passed over: always unioning root
  `target` (commit `60a0d78d`). Reason is the truer rule and one fewer sibling
  scan per Manabot checkout (~95 worktrees). Not stale-root defense: 0 of 106
  Manabot checkouts on this Machine have a root `target/`; the older hook
  never had a built root `target/debug` to clone from.
- **Drop the PR-title filter in `cochange.py`.** Passed over: a
  `--all-commits` flag (second knob for one idea) and leaving it (the flag
  would ship advertising a receipt Manabot can't make: 2 PRs of 80 commits,
  72 are `Merge commit '…'`). Loopflow's output is unchanged: its last 80
  first-parent commits on origin/main all carry `(#`. `if not files:
  continue` already drops commits with no Rust.
- **Linux: one rental, cold arm observed; reflink arm best effort.** Passed
  over: acquiring a second real-kernel box for btrfs/XFS. Rentals are
  containers on overlay storage; the brief asks for a check on a rented
  Machine, not both filesystems. Try a loopback btrfs on the rental; if the
  container refuses, write "reflink arm not run: no Linux Machine in use has
  one" in the PR. Recorded as question 1 in `scratch/questions.md`.
- **Single `seed` dict on `status --json`**, and the redundant `"target"` key
  stays in the `.loopflow-seed` file: Manabot's `bench_card_rebuild.py`
  (MTG-587 branch) reads `managym/target/.loopflow-seed` directly and
  compares it for equality with `status --json`'s `seed`. Adding a key to
  either side breaks that check.

## Passes

### Pass 1 — discovery rule, cochange, tests, QA note

Review targets 1–5. Run `test_build_cache.py` and `test_crate_test_loop.py`
under Homebrew Cargo and rustup stable
(`PATH="$HOME/.rustup/toolchains/stable-aarch64-apple-darwin/bin:$PATH"`).
Smoke `cochange.py` on Loopflow (default) and `~/src/manabot`
(`--path managym --count 80`): expect far more than 2 PRs there.

### Pass 2 — Linux check (LOO-1074)

Rent one Machine (`lf machine ondemand rent modal --hours 1 --max-usd 1`;
see memory on Linux QA rentals), probe `df -T` and
`cp -a --reflink=always`, run install → build `lf` in source checkout →
sibling worktree → `status` → `cargo build -v -p loopflow --bin lf | grep -cE
'^\s+Compiling '`. Expect on overlay/ext4: `seed     none`, no leftover
`target/` or `debug.seeding`, clean cold build. Fix only what is seen; two
suspects from reading `scripts/build_cache.py:501-511`: `ps` missing on
minimal images (crashes `status` when a daemon runs) and unresolved
`wrapper` vs `/proc/<pid>/exe` under a symlinked `$HOME`. End the rental with
`lf machine end <name>`. If the rental stalls, Pass 1 ships without it and
the Linux check becomes its own Task.

## Deferred findings

- Sparse-checkout guard in `_seed_target` (`target.parent` missing → 
  `FileNotFoundError`). Neither repository sets `core.sparseCheckout`; the
  failure needs two tracked workspaces with one excluded, and the hook's
  `|| :` swallows it. Would take a one-line guard and a test.
- Stale-root and sort-order tests for nested repos: unspellable once root is
  fallback-only.
- `CARGO_TARGET_DIR` / `build.target-dir` relocate the target outside this
  rule's view. Neither repository sets them.
- `seeds` list on `status --json` for multi-workspace repositories: none
  exists; would break Manabot's single-record consumer.
- `application_module_touches` in `cochange.py` is hardcoded to
  `rust/loopflow/src/`; empty elsewhere, which is honest output.

## Left outside the repository

After release, reinstall the hook in `~/src/manabot/.git/hooks`. No stale
root targets need cleanup.
