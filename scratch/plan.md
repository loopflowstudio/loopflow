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
- One rented Linux Machine; the Linux check closes at "cold start observed,
  reflink not run" rather than finding a btrfs box (question 1 in
  `scratch/questions.md`; the alternative is a second Linux rental with a
  copy-on-write volume).
- **Single `seed` dict on `status --json`**, and the redundant `"target"` key
  stays in the `.loopflow-seed` file: Manabot's `bench_card_rebuild.py`
  (MTG-587 branch) reads `managym/target/.loopflow-seed` directly and
  compares it for equality with `status --json`'s `seed`. Adding a key to
  either side breaks that check.

## Passes

Pass 1 complete in `60a0d78d`, `3056a82c`, `5f7ea4ba` and `a4ff14ea`. Five focused checks passed on Homebrew Cargo 1.98.1 and rustup Cargo 1.100.0. The 80-commit Manabot sample (`08818c02`) went from 2 to 44 Rust landings, including three merge commits. Loopflow's default path at `1621a0ac` counted 68 in both runs.

### Pass 2 — Linux check (LOO-1074)

On 2026-12-02, Modal Linux x86_64 built `5e9ce5bf3` with Cargo 1.100.0.
`df -T` reported filesystem `none`, type `overlay`, mount `/` for both
worktrees. `cp -a --reflink=always` failed with `Operation not supported`.
The Linux reflink case remains unverified because the sandbox's
`no new privileges` flag blocked the sudo required to mount loopback btrfs.

- `build_cache.py install` exited 0, installed sccache 0.19.0 at pin
  `ca81ec2a`, and copied the branch's exact hook script.
- `git worktree add --detach` left `target/` and `target/debug.seeding`
  absent. Both status commands exited 0. Text showed `seed     none` and
  JSON showed `"seed": null`.
- `cargo build -v -p loopflow --bin lf` exited 0 in both worktrees. The
  combined stdout and stderr logs contained 254 `Compiling` lines each.
  Cargo took 2m 26s in the source and 1m 11s in the sibling. Afterward
  sibling status still showed `seed     none`, with 2 of 2 roots loaded,
  256 Rust cache hits, and 1 miss.
- `lf machine end modal-1` returned the rental at 20:25:46 UTC. Its final
  cost ceiling estimate was $0.113692.

`scripts/testing.md` records that Linux worktrees on overlay start cold and
reuse compiler results from sccache.

Pass 3 complete in `4bf285ade7`. `cochange.py`, its README, and its tests use `rust_landings` and `landings`. All 18 tests passed, and the new keys report the same 68 Loopflow and 44 Manabot landings in the original samples.

## Review targets

All met as of the review at `79d3857a95` plus the docs fix below. The
refreshed review (`scratch/concept-review.html`) found no mismatch in the
seeding, status or co-change concepts this Task owns.

- Docs fix taken in realign (review finding 2): `scripts/testing.md` now says
  `lf wt prune --builds` lists only a root `target` and a nested seeded target
  is removed by hand. Finding 1's Task deletes that clause again.

## Review questions for ship-review

- Ship now with pruning as a follow-up Task (taken, recommended by review), or
  hold until `lf wt prune --builds` sees `managym/target`. Holding was passed
  over: pruning is Rust in shipped `lf` and a separate outcome; Manabot
  worktrees can `rm -rf managym/target` meanwhile.
- Linux check closes as "cold start observed, reflink not run" (questions.md 1).

## Deferred findings

- `lf wt prune --builds` does not see nested Cargo targets
  (`rust/loopflow-execution/src/git/build_cleanup.rs` `ROOTS` lists the
  literal root `target`). After this branch every new Manabot worktree gets a
  `managym/target` that pruning never offers (10 of 95 Manabot worktrees on
  this Machine, 5.6 GiB measured for one). Review recommends its own Task:
  `prune_builds` finds Cargo targets the way the seeder does (tracked
  `Cargo.lock` → sibling `target`, root when none) and keeps the fixed list
  for non-Cargo directories. Rust in shipped `lf` with a release behind it.
  Porting the seeder into `lf` was passed over as much larger.
  Filed as [LOO-1207](https://linear.app/loopflow/issue/LOO-1207/prune-nested-cargo-targets-with-lf-wt-prune-builds)
  under LOO-1162, Runtime's disk-reclamation work.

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
