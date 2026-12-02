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

## Design choices (marked for ship-review)

- The root fallback keeps warm starts for repositories that leave their lockfile
  untracked. Using only tracked workspaces when lockfiles exist saves a scan of
  Manabot's sibling worktrees for a root target Cargo never built there.
- `cochange.py` identifies a landing by first-parent history and counts it when
  the diff touches Rust under the selected path. This includes Manabot's merge
  commits and direct landings without a PR number in the title.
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

Pass 1 complete in `60a0d78d`, `3056a82c`, `5f7ea4ba` and `a4ff14ea`. Five focused checks passed on Homebrew Cargo 1.98.1 and rustup Cargo 1.100.0. The 80-commit Manabot sample (`08818c02`) went from 2 to 44 Rust landings, including three merge commits. Loopflow's default path at `1621a0ac` counted 68 in both runs.

### Pass 2 — Linux check (LOO-1074)

Rent one Machine (`lf machine ondemand rent modal --hours 1 --max-usd 1`;
see `.lf/qa/rented-machines.md`), probe `df -T` and
`cp -a --reflink=always`, run install → build `lf` in source checkout →
sibling worktree → `status` → `cargo build -v -p loopflow --bin lf`. Capture
both build streams, check the exit status, and count `Compiling` lines in the
log. Expect on overlay/ext4 `seed     none`, no leftover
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
- `CARGO_TARGET_DIR` / `build.target-dir` relocate the target outside this
  rule's view. Neither repository sets them.
- `seeds` list on `status --json` for multi-workspace repositories: none
  exists; would break Manabot's single-record consumer.
- `application_module_touches` in `cochange.py` is hardcoded to
  `rust/loopflow/src/`; empty elsewhere, which is honest output.

## Left outside the repository

After release, reinstall the hook in `~/src/manabot/.git/hooks`. No stale
root targets need cleanup.
