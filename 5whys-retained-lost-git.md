# 5-Whys: Retained Task Checkouts Without `.git`

**Status** — Investigation complete. Fixes built in `7a7c034895` and `2dccd08675`. See `.lf/scratch/plan.md` for verification and the separate LaunchAgent follow-up.

## What failed and who it affected

Four unretired `task_retirements` rows in `~/.lf/loopflow.db` on this Machine have failed hourly cleanup sweeps 537–556 times each with `phase='waiting'`, `cause='other'`, and:

```text
git rev-parse --absolute-git-dir: fatal: not a git repository (or any of the parent directories): .git
```

| Task | Directory | Completed | APFS dir `btime` | Contents on disk | Failures |
|---|---|---|---|---|---|
| `task_fdba33…` | `/Users/jack/src/etude.fdba33-hosted-view-a` | 2026-12-05 22:03 PST | 2026-12-05 22:50:30 PST | `.lf/prompts/20261205-225030-RvtJ7S-steer.md`, `…-225053-SHtfe2-steer.md` | 556 |
| `task_4f11a5…` (MTG-125) | `/Users/jack/src/etude.measure-whether-mirror-match-training` | 2026-10-17 UTC | 2026-10-22 12:49:27 PDT | `.runs/etu125-overnight/…`, `.runs/etu125-10k/…` | 539 |
| `task_84c064…` (MTG-181) | `/Users/jack/src/manabot.mtg-181-trial-two-seat` | 2026-10-25 UTC | 2026-10-25 → `btime` 2026-11-17 18:41:18 PST | `.runs/mtg181/follow.{stdout,stderr}.log` | 539 |
| `task_f72151…` (MTG-174) | `/Users/jack/src/manabot.elemental-ten-dollar` | 2026-10-27 UTC | 2026-11-17 18:41:18 PST | `.runs/mtg174-training-report-owner.{stdout,stderr}.log` (still appending Jan 2 09:59, 8.3 MB) | 537 |

After PR #2557 (`7f1ddd`), these rows surface as repeated-failure `other` blockers needing manual intervention instead of clear retirement guidance, while continuing to fail every hourly sweep.

## Contradiction of the leading theory

The Task brief hypothesized that a past retirement or worktree cleanup path deleted `.git` while leaving working-tree files behind. **That did not happen on any of the four directories:**

- None of the four paths appear in `git worktree list` or `<main>/.git/worktrees/` for `etude` or `manabot`.
- Every directory's APFS inode creation time (`btime`) is **after** its Task was created and **after** its worktree had already been removed (and after Task completion).
- None of the four directories contain any repository source files—only runtime `.lf/prompts/*-steer.md` (1 case) or `.runs/` logs (3 cases).

Separately, a probe against `git worktree remove --force` (Git 2.50.1) showed a **secondary partial-teardown risk**: if `git worktree remove --force <wt>` hits an unremovable entry (e.g., `Permission denied` on a read-only subdirectory), Git returns exit 255 and leaves `<wt>` on disk, **yet still deletes `<main>/.git/worktrees/<name>`**, leaving `<wt>/.git` as a dangling `gitdir:` pointer where `git rev-parse --absolute-git-dir` fails with `fatal: not a git repository: …`. That hits the exact same retirement failure path on the next sweep.

## Causal chains

### Chain 1 (Loopflow bug): `etude.fdba33-hosted-view-a`

1. **Why did `/Users/jack/src/etude.fdba33-hosted-view-a` exist without `.git`?**
   It was created from scratch at `2026-12-05 22:50:30 PST` (`btime` matches to the second) by `prompt::write_prompt_log()` writing `.lf/prompts/20261205-225030-RvtJ7S-steer.md` (and a retry 23s later: `20261205-225053-SHtfe2-steer.md`).
2. **Why did `write_prompt_log()` run on an already-deleted checkout?**
   By `2026-12-05 18:39 PST` (`2026-12-06T02:39:28Z`, `lf.log.2`), the directory was already missing (`file journal append failed … No such file or directory`). Interactive Session `157f1c5750674d2f95ee460ce088e29f` (`held_terminal_id = 80d83320-…`, alive Dec 4 21:47 – Dec 8 07:59) remained open (before PR #2258 blocked deleting a live Session's checkout). When Task `fdba33` completed at `22:03:16 PST`, Loopflow emitted completion steer `77096c1e` at `22:50:30 PST`, and `steer::render()` called `prompt::write_prompt_log(repo, …, "steer", None)` with the Session's vanished `cwd`.
3. **Why did `write_prompt_log()` resurrect the vanished checkout directory?**
   `rust/loopflow-execution/src/prompt/mod.rs:1663` calls `fs::create_dir_all(repo_root.join(".lf/prompts"))` without checking whether `repo_root` exists. Immediately after, `crate::git::exclude()` treats `GitError::CommandFailed` ("not a git repository") as `Ok(())`, so the write succeeded silently into a brand-new plain directory.
4. **Why wasn't this caught when vanished checkouts were addressed in PR #2258 (`51ae136813`, Dec 26)?**
   PR #2258 added a guard in `context_block::write_context_file()` (`// Never recreate a vanished checkout to hold its context manifest.`), falling back to `home.join("context-deliveries")`, but missed `prompt::write_prompt_log()` (used by `steer::render()` from the exact same `lf __context-block` hook and from chat/launch wakes), `harness/antigravity.rs::launch_folder()`, and `git/scratch.rs::ensure()`.

### Chain 2 (External `LaunchAgents`): the other three directories

1. **Why did `etude.measure-whether-mirror-match-training`, `manabot.mtg-181-trial-two-seat`, and `manabot.elemental-ten-dollar` exist without `.git`?**
   Their worktrees and branches were deleted after October 2026 completion, but user-installed plists in `~/Library/LaunchAgents/` still target `.runs/…` inside those paths for `StandardOutPath`/`StandardErrorPath`:
   - `com.manabot.etu125-*.plist` → `/Users/jack/src/etude.measure-whether-mirror-match-training/.runs/…` (`btime` Oct 22 12:49:27)
   - `gg.manabot.mtg181.grid-follower.plist` → `/Users/jack/src/manabot.mtg-181-trial-two-seat/.runs/…` (`btime` Nov 17 18:41:18)
   - `gg.manabot.mtg174.training-report.plist` → `/Users/jack/src/manabot.elemental-ten-dollar/.runs/…` (`btime` Nov 17 18:41:18; still running and writing `mtg174-training-report-owner.stderr.log` as of Jan 2 09:59)
2. **Why did `task_retirements` pick them up in December?**
   Their `workspaces` rows migrated on Dec 6 (`workspace_delivery`) with `ended_at IS NULL`; when `end_finished_work_state` ran on Dec 7, `pending_retirements()` enqueued them (`due_at` Dec 7 09:18:49 PST).

### Chain 3 (Loopflow retirement bug): infinite `fatal: not a git repository` loop

1. **Why did all four rows fail 537–556 hourly sweeps instead of reporting a clear hold?**
   `retirement::advance()` (`rust/loopflow-execution/src/ops/task/retirement.rs:291`) checks `checkout.is_dir()` and immediately calls `lock_task_pr_mutation(checkout)`, which runs `git rev-parse --absolute-git-dir`. On any directory without valid `.git` metadata (resurrected plain dir, external dir, or dangling `.git` after a partial `git worktree remove` failure), this fails with `GitError::CommandFailed` before `unsettled_work`, `close_shells`, or `prepare_deletion` can run, and `record_retained()` classifies it as `RetirementCause::Other` with hourly backoff forever.
2. **Why would even reaching `wt.rs` fail or give bad advice?**
   - `wt::retained_delivery()` calls `git::current_branch(checkout)` and returns raw `GitError` when `.git` is missing/dangling.
   - `wt::BranchDeletion::require_checkout()` (hit by both completed and abandoned retirement) calls `mismatched_checkout(checkout)`, which tells the user to run `git -C <path> worktree remove .`—a command that fails with `fatal: not a git repository` on a plain or partially torn-down directory.
